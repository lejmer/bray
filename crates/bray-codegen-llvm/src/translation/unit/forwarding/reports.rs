use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirStorageId, MirStoreKind, MirTerminatorKind,
    MirUnit, MirValueId,
};

/// Reports that their producers write straight into the storage that first receives
/// them, so the intermediate report storage or block parameter is never materialized.
#[derive(Default)]
pub(in crate::translation::unit) struct ForwardedReports {
    destinations: BTreeMap<MirBlockId, MirPlace>,
    parameters: BTreeMap<MirValueId, MirPlace>,
    results: BTreeMap<MirOperationId, ReportDestination>,
    constructed: BTreeMap<MirValueId, MirPlace>,
    direct_panics: BTreeSet<MirBlockId>,
    moves: BTreeSet<MirOperationId>,
}

/// Where a report construction writes its report.
pub(in crate::translation::unit) enum ReportDestination {
    /// The storage its only use initializes.
    Place(MirPlace),
    /// The incoming outcome, because its block panics directly to the caller.
    Outcome,
}

impl ForwardedReports {
    /// Returns the destination a failure route into `target` takes its report into.
    pub(in crate::translation::unit) fn destination(&self, target: MirBlockId) -> Option<&MirPlace> {
        self.destinations.get(&target)
    }

    /// Returns the storage each incoming edge initializes in place of this parameter.
    pub(in crate::translation::unit) fn parameter(&self, parameter: MirValueId) -> Option<&MirPlace> {
        self.parameters.get(&parameter)
    }

    /// Returns whether a value's report already rests in `destination`, so an edge that
    /// carries it to a parameter resting there transfers nothing.
    pub(in crate::translation::unit) fn rests_in(&self, value: MirValueId, destination: &MirPlace) -> bool {
        self.parameters.get(&value) == Some(destination) || self.constructed.get(&value) == Some(destination)
    }

    /// Returns where a report construction writes its report instead of producing a value.
    pub(in crate::translation::unit) fn result(&self, operation: MirOperationId) -> Option<&ReportDestination> {
        self.results.get(&operation)
    }

    /// Returns whether a block's panic only publishes a report constructed in the outcome.
    pub(in crate::translation::unit) fn is_direct_panic(&self, block: MirBlockId) -> bool {
        self.direct_panics.contains(&block)
    }

    /// Returns whether a move is already performed by its producer.
    pub(in crate::translation::unit) fn is_forwarded(&self, operation: MirOperationId) -> bool {
        self.moves.contains(&operation)
    }
}

/// Finds report transfers that can initialize their destination directly. A failure
/// edge forwards when its single-predecessor target moves the otherwise unused edge
/// report. A report block parameter forwards when its only use initializes a storage.
pub(in crate::translation::unit) fn forwarded_reports(
    unit: &MirUnit,
    is_report: impl Fn(bray_symbols::TypeId) -> bool,
) -> ForwardedReports {
    let mut forwarded = ForwardedReports::default();

    forward_failure_edges(unit, &mut forwarded);
    forward_parameters(unit, &is_report, &mut forwarded);
    forward_constructions(unit, &mut forwarded);

    forwarded
}

fn forward_failure_edges(unit: &MirUnit, forwarded: &mut ForwardedReports) {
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
            let operation = unit.operation(*operation).expect("MIR block retains its operations");

            bray_ir::for_each_operation_storage(operation.kind(), |storage| {
                *references.entry(storage).or_default() += 1;
            });
        }
    }

    for block in unit.blocks() {
        let MirTerminatorKind::CheckCallOutcome { panicked, cancelled, completed_report, .. } =
            block.terminator().kind()
        else {
            continue;
        };

        let report = panicked.report();

        if !report.projections().is_empty()
            || cancelled.report() != report
            || completed_report
                .as_ref()
                .is_some_and(|completed| completed.storage() == report.storage())
        {
            continue;
        }

        let mut candidates = Vec::new();
        let mut terminator_references = 0;

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |storage| {
            terminator_references += usize::from(storage == report.storage());
        });

        for target in [panicked.target(), cancelled.target()] {
            if super::super::edge::empty_unreachable_target(unit, target)
                || candidates.iter().any(|(existing, _, _)| *existing == target)
            {
                continue;
            }

            let Some((operation, destination)) = (predecessors.get(&target) == Some(&1) && target != unit.entry())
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
}

fn forward_parameters(
    unit: &MirUnit,
    is_report: &impl Fn(bray_symbols::TypeId) -> bool,
    forwarded: &mut ForwardedReports,
) {
    let mut uses = BTreeMap::<MirValueId, usize>::new();

    // Storages read or written by terminators whose edges enter each block.
    let mut entering = BTreeMap::<MirBlockId, BTreeSet<MirStorageId>>::new();

    let mut count = |operand: &MirOperand| {
        if let MirOperand::Value(value) = operand {
            *uses.entry(*value).or_default() += 1;
        }
    };

    for block in unit.blocks() {
        for operation in block.operations() {
            unit.operation(*operation)
                .expect("MIR block retains its operations")
                .kind()
                .for_each_operand(&mut count);
        }

        let terminator = block.terminator().kind();
        let mut storages = BTreeSet::new();

        terminator.for_each_input(&mut count);

        bray_ir::for_each_terminator_storage(terminator, |storage| {
            storages.insert(storage);
        });

        terminator.for_each_edge(|edge| {
            for argument in edge.arguments() {
                argument.for_each_operand(&mut count);
            }

            entering.entry(edge.target()).or_default().extend(storages.iter().copied());
        });
    }

    for (id, block) in unit.blocks_with_ids() {
        for parameter in block.parameters() {
            let ty = unit.value(*parameter).expect("block parameter has its checked type").ty();

            if !is_report(ty) || uses.get(parameter) != Some(&1) {
                continue;
            }

            let Some((operation, destination)) = first_parameter_move(unit, id, *parameter, ty) else {
                continue;
            };

            // Each incoming edge writes the destination before its other arguments settle.
            if entering
                .get(&id)
                .is_some_and(|storages| storages.contains(&destination.storage()))
            {
                continue;
            }

            forwarded.parameters.insert(*parameter, destination);
            forwarded.moves.insert(operation);
        }
    }

    // A parameter that its block only carries on to parameters resting in one storage rests
    // there too, so cleanup edges pass a report along without materializing it.
    loop {
        let mut changed = false;

        for (id, block) in unit.blocks_with_ids() {
            for parameter in block.parameters() {
                let ty = unit.value(*parameter).expect("block parameter has its checked type").ty();

                if !is_report(ty) || forwarded.parameters.contains_key(parameter) {
                    continue;
                }

                let Some(destination) = carried_destination(unit, forwarded, &uses, id, *parameter) else {
                    continue;
                };

                if entering
                    .get(&id)
                    .is_some_and(|storages| storages.contains(&destination.storage()))
                {
                    continue;
                }

                forwarded.parameters.insert(*parameter, destination);
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }
}

/// Returns the storage a value rests in when its block's terminator only carries it along
/// edges to parameters that all rest in that storage, and the block never touches it.
fn carried_destination(
    unit: &MirUnit,
    forwarded: &ForwardedReports,
    uses: &BTreeMap<MirValueId, usize>,
    block: MirBlockId,
    value: MirValueId,
) -> Option<MirPlace> {
    let operand = MirOperand::Value(value);
    let home = unit.block(block)?;
    let terminator = home.terminator().kind();
    let mut destination: Option<MirPlace> = None;
    let mut carried = 0;
    let mut consistent = true;

    terminator.for_each_edge(|edge| {
        let parameters = unit.block(edge.target()).map(bray_ir::MirBlock::parameters);

        for (index, argument) in edge.arguments().iter().enumerate() {
            if argument != &operand {
                continue;
            }

            carried += 1;

            let target = parameters
                .and_then(|parameters| parameters.get(index))
                .and_then(|parameter| forwarded.parameters.get(parameter));

            match (target, &destination) {
                (Some(target), None) => destination = Some(target.clone()),
                (Some(target), Some(existing)) if target == existing => {}
                _ => consistent = false,
            }
        }
    });

    // A panic terminator names its report besides carrying it along its cleanup edge.
    let named = usize::from(matches!(terminator, MirTerminatorKind::Panic { report, .. } if report == &operand));

    let destination = destination.filter(|_| consistent)?;

    if uses.get(&value) != Some(&(carried + named)) {
        return None;
    }

    let mut touched = false;

    for operation in home.operations() {
        bray_ir::for_each_operation_storage(
            unit.operation(*operation).expect("MIR block retains its operations").kind(),
            |storage| touched |= storage == destination.storage(),
        );
    }

    bray_ir::for_each_terminator_storage(terminator, |storage| {
        touched |= storage == destination.storage();
    });

    (!touched).then_some(destination)
}

fn forward_constructions(unit: &MirUnit, forwarded: &mut ForwardedReports) {
    let mut uses = BTreeMap::<MirValueId, usize>::new();

    let mut count = |operand: &MirOperand| {
        if let MirOperand::Value(value) = operand {
            *uses.entry(*value).or_default() += 1;
        }
    };

    for block in unit.blocks() {
        for operation in block.operations() {
            unit.operation(*operation)
                .expect("MIR block retains its operations")
                .kind()
                .for_each_operand(&mut count);
        }

        let terminator = block.terminator().kind();

        terminator.for_each_input(&mut count);

        terminator.for_each_edge(|edge| {
            for argument in edge.arguments() {
                argument.for_each_operand(&mut count);
            }
        });
    }

    for (id, block) in unit.blocks_with_ids() {
        let operations = block.operations();

        for (position, operation_id) in operations.iter().enumerate() {
            let operation = unit.operation(*operation_id).expect("MIR block retains its operations");

            let (MirOperationKind::PanicReport(_), Some(result)) = (operation.kind(), operation.result()) else {
                continue;
            };

            let value = MirOperand::Value(result);
            let terminator = block.terminator().kind();
            let mut panic_uses = 0;

            terminator.for_each_input(|operand| panic_uses += usize::from(operand == &value));

            terminator.for_each_edge(|edge| {
                panic_uses += edge.arguments().iter().filter(|argument| *argument == &value).count();
            });

            // The block's direct panic to the caller holds every use of the report.
            let direct = match terminator {
                MirTerminatorKind::Panic { report, .. } => {
                    report == &value && super::super::edge::direct_panic(unit, terminator)
                }
                MirTerminatorKind::PropagatePanic { report, .. } => report == &value,
                _ => false,
            };

            if position + 1 == operations.len() && uses.get(&result) == Some(&panic_uses) && direct {
                forwarded.results.insert(*operation_id, ReportDestination::Outcome);
                forwarded.direct_panics.insert(id);

                continue;
            }

            // A report that cleanup edges carry to one slot is constructed in that slot.
            if position + 1 == operations.len()
                && let Some(destination) = carried_destination(unit, forwarded, &uses, id, result)
            {
                forwarded.constructed.insert(result, destination.clone());

                forwarded.results.insert(*operation_id, ReportDestination::Place(destination));

                continue;
            }

            if uses.get(&result) != Some(&1) {
                continue;
            }

            let mut earlier = BTreeSet::new();

            for later in &operations[position + 1..] {
                let later_operation = unit.operation(*later).expect("MIR block retains its operations");

                let mut reads = false;

                later_operation.kind().for_each_operand(|operand| reads |= operand == &value);

                if !reads {
                    bray_ir::for_each_operation_storage(later_operation.kind(), |storage| {
                        earlier.insert(storage);
                    });

                    continue;
                }

                // Operations before the store run after the report reaches its destination.
                if let MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination,
                    value: stored,
                } = later_operation.kind()
                    && stored == &value
                    && destination.projections().is_empty()
                    && !earlier.contains(&destination.storage())
                {
                    forwarded
                        .results
                        .insert(*operation_id, ReportDestination::Place(destination.clone()));

                    forwarded.moves.insert(*later);
                }

                break;
            }
        }
    }
}

fn first_parameter_move(
    unit: &MirUnit,
    target: MirBlockId,
    parameter: MirValueId,
    ty: bray_symbols::TypeId,
) -> Option<(MirOperationId, MirPlace)> {
    let value = MirOperand::Value(parameter);
    let mut earlier = BTreeSet::new();

    for id in unit.block(target)?.operations() {
        let operation = unit.operation(*id).expect("MIR block retains its operations");

        let mut reads = false;

        operation.kind().for_each_operand(|operand| reads |= operand == &value);

        if !reads {
            bray_ir::for_each_operation_storage(operation.kind(), |storage| {
                earlier.insert(storage);
            });

            continue;
        }

        let MirOperationKind::Store {
            kind: MirStoreKind::Initialize,
            destination,
            value: stored,
        } = operation.kind()
        else {
            return None;
        };

        // Earlier operations run after the edges write the destination, so they must not see it.
        return (stored == &value
            && destination.projections().is_empty()
            && destination.ty() == ty
            && !earlier.contains(&destination.storage()))
        .then(|| (*id, destination.clone()));
    }

    None
}

fn first_report_move(unit: &MirUnit, target: MirBlockId, report: &MirPlace) -> Option<(MirOperationId, MirPlace)> {
    let block = unit.block(target)?;

    if !block.parameters().is_empty() {
        return None;
    }

    let mut earlier = BTreeSet::new();

    for id in block.operations() {
        let operation = unit.operation(*id).expect("MIR block retains its operations");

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
        MirBlockId, MirBlockKind, MirEdge, MirOperand, MirOperationKind, MirPlace, MirRuntimeReference,
        MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirValueId,
    };
    use bray_runtime_interface::RuntimeAbiRole;

    use super::super::fixture::{Fixture, constructed, fixture};
    use super::forwarded_reports;

    fn forwarded(unit: &MirUnit, panicked: MirBlockId) -> Option<MirPlace> {
        forwarded_reports(unit, |_| true).destination(panicked).cloned()
    }

    #[test]
    fn failure_routes_take_reports_into_their_first_destination() {
        let Fixture { builder, entry, panicked, primary, .. } = fixture();

        let unit = builder.finish(entry);
        let reports = forwarded_reports(&unit, |_| true);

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
        let Fixture {
            mut builder,
            source,
            entry,
            panicked,
            report,
            primary,
            ..
        } = fixture();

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

    /// A join whose report parameter initializes `primary`, entered with `report` moved.
    fn joined(uses: usize) -> (MirUnit, MirValueId, MirPlace) {
        let Fixture { mut builder, source, entry, report, primary, .. } = fixture();

        let join = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let parameter = builder
            .push_block_parameter(join, source.clone(), report.ty())
            .expect("fixture parameter must fit its identity space");

        for _ in 0..uses {
            builder
                .push_operation(
                    join,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: primary.clone(),
                        value: MirOperand::Value(parameter),
                    },
                    None,
                )
                .expect("fixture operation must fit its identity space");
        }

        builder.set_terminator(join, source.clone(), MirTerminatorKind::Unreachable);

        let start = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        builder.set_terminator(
            start,
            source,
            MirTerminatorKind::Goto(MirEdge::new(join, [MirOperand::Move(report)])),
        );

        (builder.finish(entry), parameter, primary)
    }

    #[test]
    fn report_parameters_initialize_their_single_destination() {
        let (unit, parameter, primary) = joined(1);

        let reports = forwarded_reports(&unit, |_| true);

        assert_eq!(reports.parameter(parameter), Some(&primary));
    }

    #[test]
    fn reused_report_parameters_keep_their_carrier() {
        let (unit, parameter, _) = joined(2);

        assert_eq!(forwarded_reports(&unit, |_| true).parameter(parameter), None);
    }

    #[test]
    fn other_parameters_keep_their_carrier() {
        let (unit, parameter, _) = joined(1);

        assert_eq!(forwarded_reports(&unit, |_| false).parameter(parameter), None);
    }

    #[test]
    fn constructed_reports_build_in_the_slot_they_initialize() {
        let (unit, construction, block, primary) = constructed(|builder, block, report, primary| {
            let source = MirSourceAnchor::from(bray_testing::test_bound_unit(612).key().source());

            builder
                .push_operation(
                    block,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: primary.clone(),
                        value: report,
                    },
                    None,
                )
                .expect("fixture operation must fit its identity space");

            builder.set_terminator(block, source, MirTerminatorKind::Unreachable);
        });

        let reports = forwarded_reports(&unit, |_| true);

        assert!(matches!(
            reports.result(construction),
            Some(super::ReportDestination::Place(place)) if *place == primary
        ));

        assert!(!reports.is_direct_panic(block));
    }

    #[test]
    fn directly_propagated_reports_build_in_the_outcome() {
        let (unit, construction, block, _) = constructed(|builder, block, report, _| {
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

        let reports = forwarded_reports(&unit, |_| true);

        assert!(matches!(reports.result(construction), Some(super::ReportDestination::Outcome)));
        assert!(reports.is_direct_panic(block));
    }

    #[test]
    fn cleanup_carried_panics_build_in_their_final_slot() {
        let mut carriers = Vec::new();

        let (unit, construction, _, primary) = constructed(|builder, block, report, primary| {
            let source = MirSourceAnchor::from(bray_testing::test_bound_unit(612).key().source());

            let broadcast = builder
                .push_block(source.clone(), MirBlockKind::CleanupBroadcast)
                .expect("fixture block must fit its identity space");

            let resolution = builder
                .push_block(source.clone(), MirBlockKind::LifecycleResolution)
                .expect("fixture block must fit its identity space");

            let [carried, received] = [broadcast, resolution].map(|target| {
                builder
                    .push_block_parameter(target, source.clone(), primary.ty())
                    .expect("fixture parameter must fit its identity space")
            });

            carriers.extend([carried, received]);

            builder.set_terminator(
                block,
                source.clone(),
                MirTerminatorKind::Panic {
                    report: report.clone(),
                    cleanup: bray_ir::MirCleanupEdge::new(
                        bray_ir::MirCleanupPhase::TaskCancellation,
                        MirEdge::new(broadcast, [report]),
                    ),
                },
            );

            builder.set_terminator(
                broadcast,
                source.clone(),
                MirTerminatorKind::ContinueCleanup(bray_ir::MirCleanupEdge::new(
                    bray_ir::MirCleanupPhase::LifecycleResolution,
                    MirEdge::new(resolution, [MirOperand::Value(carried)]),
                )),
            );

            builder
                .push_operation(
                    resolution,
                    source.clone(),
                    MirOperationKind::Store {
                        kind: MirStoreKind::Initialize,
                        destination: primary.clone(),
                        value: MirOperand::Value(received),
                    },
                    None,
                )
                .expect("fixture operation must fit its identity space");

            builder.set_terminator(resolution, source, MirTerminatorKind::Unreachable);
        });

        let reports = forwarded_reports(&unit, |_| true);

        assert!(matches!(
            reports.result(construction),
            Some(super::ReportDestination::Place(place)) if *place == primary
        ));

        for carrier in carriers {
            assert_eq!(reports.parameter(carrier), Some(&primary));
        }
    }
}
