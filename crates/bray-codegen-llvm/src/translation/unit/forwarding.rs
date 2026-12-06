use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlockId, MirOperand, MirOperationId, MirOperationKind, MirPlace, MirStorageId,
    MirStoreKind, MirTerminatorKind, MirUnit, MirValueId,
};

/// Reports that their producers write straight into the storage that first receives
/// them, so the intermediate report storage or block parameter is never materialized.
#[derive(Default)]
pub(super) struct ForwardedReports {
    destinations: BTreeMap<MirBlockId, MirPlace>,
    parameters: BTreeMap<MirValueId, MirPlace>,
    results: BTreeMap<MirOperationId, ReportDestination>,
    constructed: BTreeMap<MirValueId, MirPlace>,
    direct_panics: BTreeSet<MirBlockId>,
    moves: BTreeSet<MirOperationId>,
}

/// Where a report construction writes its report.
pub(super) enum ReportDestination {
    /// The storage its only use initializes.
    Place(MirPlace),
    /// The incoming outcome, because its block panics directly to the caller.
    Outcome,
}

impl ForwardedReports {
    /// Returns the destination a failure route into `target` takes its report into.
    pub(super) fn destination(&self, target: MirBlockId) -> Option<&MirPlace> {
        self.destinations.get(&target)
    }

    /// Returns the storage each incoming edge initializes in place of this parameter.
    pub(super) fn parameter(&self, parameter: MirValueId) -> Option<&MirPlace> {
        self.parameters.get(&parameter)
    }

    /// Returns whether a value's report already rests in `destination`, so an edge that
    /// carries it to a parameter resting there transfers nothing.
    pub(super) fn rests_in(&self, value: MirValueId, destination: &MirPlace) -> bool {
        self.parameters.get(&value) == Some(destination)
            || self.constructed.get(&value) == Some(destination)
    }

    /// Returns where a report construction writes its report instead of producing a value.
    pub(super) fn result(&self, operation: MirOperationId) -> Option<&ReportDestination> {
        self.results.get(&operation)
    }

    /// Returns whether a block's panic only publishes a report constructed in the outcome.
    pub(super) fn is_direct_panic(&self, block: MirBlockId) -> bool {
        self.direct_panics.contains(&block)
    }

    /// Returns whether a move is already performed by its producer.
    pub(super) fn is_forwarded(&self, operation: MirOperationId) -> bool {
        self.moves.contains(&operation)
    }
}

/// Finds report transfers that can initialize their destination directly. A failure
/// edge forwards when its single-predecessor target moves the otherwise unused edge
/// report. A report block parameter forwards when its only use initializes a storage.
pub(super) fn forwarded_reports(
    unit: &MirUnit,
    is_report: impl Fn(bray_symbols::TypeId) -> bool,
) -> ForwardedReports {
    let mut forwarded = ForwardedReports::default();

    forward_failure_edges(unit, &mut forwarded);
    forward_parameters(unit, &is_report, &mut forwarded);
    forward_constructions(unit, &mut forwarded);

    forwarded
}

/// The report storage that every failure propagation of a unit moves to its caller,
/// placed directly in the incoming outcome context.
pub(super) struct ResidentReport {
    storage: MirStorageId,
    region: BTreeSet<MirBlockId>,
}

impl ResidentReport {
    pub(super) const fn storage(&self) -> MirStorageId {
        self.storage
    }

    /// Returns whether the resident report may hold a value when `block` runs. Calls
    /// there need their own outcome context.
    pub(super) fn may_be_live(&self, block: MirBlockId) -> bool {
        self.region.contains(&block)
    }
}

/// Finds a report storage moved by failure propagation that can rest in the incoming
/// outcome. The blocks reachable from its references cover every point where it may
/// hold a report, and none of them may complete normally, so the caller never observes
/// a stale report.
pub(super) fn resident_report(
    unit: &MirUnit,
    is_report: impl Fn(bray_symbols::TypeId) -> bool,
) -> Option<ResidentReport> {
    let mut incoming = BTreeMap::<MirBlockId, Vec<&[MirOperand]>>::new();

    for block in unit.blocks() {
        block.terminator().kind().for_each_edge(|edge| {
            incoming
                .entry(edge.target())
                .or_default()
                .push(edge.arguments());
        });
    }

    let propagated = unit.blocks().iter().filter_map(|block| match block.terminator().kind() {
        MirTerminatorKind::PropagatePanic { report, .. }
        | MirTerminatorKind::PropagateCancellation { report, .. } => Some(report),
        _ => None,
    });

    let mut references = BTreeMap::<MirStorageId, usize>::new();

    for block in unit.blocks() {
        for operation in block.operations() {
            bray_ir::for_each_operation_storage(
                unit.operation(*operation)
                    .expect("MIR block retains its operations")
                    .kind(),
                |storage| *references.entry(storage).or_default() += 1,
            );
        }

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |storage| {
            *references.entry(storage).or_default() += 1;
        });
    }

    let mut candidates: Vec<_> = published_storages(unit, &incoming, propagated)?
        .into_iter()
        .filter(|storage| {
            unit.storage(*storage).is_some_and(|declaration| {
                matches!(declaration.kind(), bray_ir::MirStorageKind::Temporary)
                    && is_report(declaration.ty())
            })
        })
        .collect();

    // Other propagated slots reach the caller only where the resident slot owns nothing,
    // so the most used slot rests in the outcome.
    candidates.sort_by_key(|storage| std::cmp::Reverse(references.get(storage).copied()));

    candidates.into_iter().find_map(|storage| {
        resident_region(unit, storage).map(|region| ResidentReport { storage, region })
    })
}

/// Returns the whole storages that propagated reports move. Cleanup edges carry reports
/// as block parameters, so the search follows them to their sources.
fn published_storages<'unit>(
    unit: &'unit MirUnit,
    incoming: &BTreeMap<MirBlockId, Vec<&'unit [MirOperand]>>,
    reports: impl Iterator<Item = &'unit MirOperand>,
) -> Option<BTreeSet<MirStorageId>> {
    let mut pending: Vec<_> = reports.collect();
    let mut published = BTreeSet::new();
    let mut visited = BTreeSet::new();

    while let Some(report) = pending.pop() {
        match report {
            MirOperand::Immediate { .. } => {}
            MirOperand::Move(place) if place.projections().is_empty() => {
                published.insert(place.storage());
            }
            MirOperand::Value(value) if visited.insert(*value) => {
                let block = match unit.value(*value)?.origin() {
                    bray_ir::MirValueOrigin::BlockParameter(block) => block,
                    // A fresh panic owns no slot, like an empty report.
                    bray_ir::MirValueOrigin::Operation(operation)
                        if matches!(
                            unit.operation(operation)?.kind(),
                            MirOperationKind::PanicReport(_)
                        ) =>
                    {
                        continue;
                    }
                    bray_ir::MirValueOrigin::Operation(_) => return None,
                };

                let index = unit
                    .block(block)?
                    .parameters()
                    .iter()
                    .position(|parameter| parameter == value)?;

                for arguments in incoming.get(&block).into_iter().flatten() {
                    pending.push(arguments.get(index)?);
                }
            }
            MirOperand::Value(_) => {}
            _ => return None,
        }
    }

    Some(published)
}

fn resident_region(unit: &MirUnit, storage: MirStorageId) -> Option<BTreeSet<MirBlockId>> {
    let mut pending = Vec::new();

    for (id, block) in unit.blocks_with_ids() {
        let mut references = false;

        for operation in block.operations() {
            bray_ir::for_each_operation_storage(
                unit.operation(*operation)
                    .expect("MIR block retains its operations")
                    .kind(),
                |referenced| references |= referenced == storage,
            );
        }

        bray_ir::for_each_terminator_storage(block.terminator().kind(), |referenced| {
            references |= referenced == storage;
        });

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
pub(super) fn local_outcome_aliases(
    unit: &MirUnit,
    is_report: impl Fn(bray_symbols::TypeId) -> bool,
) -> BTreeSet<MirStorageId> {
    let whole = |place: &MirPlace| place.projections().is_empty();
    let mut rejected = BTreeSet::new();
    let mut received = BTreeMap::<MirStorageId, Vec<MirBlockId>>::new();

    for block in unit.blocks() {
        for operation in block.operations() {
            let kind = unit
                .operation(*operation)
                .expect("MIR block retains its operations")
                .kind();

            let consumed = match kind {
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination,
                    value: MirOperand::Move(source),
                } if whole(source) && destination.storage() != source.storage() => {
                    Some(source.storage())
                }
                MirOperationKind::SuppressReport { incident, .. } if whole(incident) => {
                    Some(incident.storage())
                }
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
            MirTerminatorKind::CheckCallOutcome {
                completed,
                panicked,
                cancelled,
                completed_report,
            } => [
                (Some(panicked.report()), panicked.target()),
                (Some(cancelled.report()), cancelled.target()),
                (completed_report.as_ref(), completed.target()),
            ]
            .into_iter()
            .filter_map(|(report, target)| {
                report
                    .filter(|report| whole(report))
                    .map(|report| (report.storage(), target))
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
                matches!(declaration.kind(), bray_ir::MirStorageKind::Temporary)
                    && is_report(declaration.ty())
            })
        })
        .filter(|(storage, targets)| {
            targets
                .iter()
                .all(|target| consumed_before_calls(unit, *target, *storage))
        })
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
            let kind = unit
                .operation(*operation)
                .expect("MIR block retains its operations")
                .kind();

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
            let operation = unit
                .operation(*operation)
                .expect("MIR block retains its operations");

            bray_ir::for_each_operation_storage(operation.kind(), |storage| {
                *references.entry(storage).or_default() += 1;
            });
        }
    }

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

            entering
                .entry(edge.target())
                .or_default()
                .extend(storages.iter().copied());
        });
    }

    for (id, block) in unit.blocks_with_ids() {
        for parameter in block.parameters() {
            let ty = unit
                .value(*parameter)
                .expect("block parameter has its checked type")
                .ty();

            if !is_report(ty) || uses.get(parameter) != Some(&1) {
                continue;
            }

            let Some((operation, destination)) = first_parameter_move(unit, id, *parameter, ty)
            else {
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
                let ty = unit
                    .value(*parameter)
                    .expect("block parameter has its checked type")
                    .ty();

                if !is_report(ty) || forwarded.parameters.contains_key(parameter) {
                    continue;
                }

                let Some(destination) = carried_destination(unit, forwarded, &uses, id, *parameter)
                else {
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
    let named = usize::from(
        matches!(terminator, MirTerminatorKind::Panic { report, .. } if report == &operand),
    );

    let destination = destination.filter(|_| consistent)?;

    if uses.get(&value) != Some(&(carried + named)) {
        return None;
    }

    let mut touched = false;

    for operation in home.operations() {
        bray_ir::for_each_operation_storage(
            unit.operation(*operation)
                .expect("MIR block retains its operations")
                .kind(),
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
            let operation = unit
                .operation(*operation_id)
                .expect("MIR block retains its operations");

            let (MirOperationKind::PanicReport(_), Some(result)) =
                (operation.kind(), operation.result())
            else {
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
                    report == &value && super::edge::direct_panic(unit, terminator)
                }
                MirTerminatorKind::PropagatePanic { report, .. } => report == &value,
                _ => false,
            };

            if position + 1 == operations.len() && uses.get(&result) == Some(&panic_uses) && direct
            {
                forwarded.results.insert(*operation_id, ReportDestination::Outcome);
                forwarded.direct_panics.insert(id);

                continue;
            }

            // A report that cleanup edges carry to one slot is constructed in that slot.
            if position + 1 == operations.len()
                && let Some(destination) = carried_destination(unit, forwarded, &uses, id, result)
            {
                forwarded.constructed.insert(result, destination.clone());

                forwarded
                    .results
                    .insert(*operation_id, ReportDestination::Place(destination));

                continue;
            }

            if uses.get(&result) != Some(&1) {
                continue;
            }

            let mut earlier = BTreeSet::new();

            for later in &operations[position + 1..] {
                let later_operation = unit
                    .operation(*later)
                    .expect("MIR block retains its operations");

                let mut reads = false;

                later_operation
                    .kind()
                    .for_each_operand(|operand| reads |= operand == &value);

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
        let operation = unit
            .operation(*id)
            .expect("MIR block retains its operations");

        let mut reads = false;

        operation
            .kind()
            .for_each_operand(|operand| reads |= operand == &value);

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
        MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind, MirValueId,
    };
    use bray_runtime_interface::RuntimeAbiRole;

    use super::{forwarded_reports, local_outcome_aliases, resident_report};

    struct Fixture {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        entry: MirBlockId,
        completed: MirBlockId,
        panicked: MirBlockId,
        cancelled: MirBlockId,
        report: MirPlace,
        primary: MirPlace,
    }

    /// A checked call whose panic route moves its report into a primary slot and propagates it.
    fn fixture() -> Fixture {
        let bound = bray_testing::test_bound_unit(612);
        let source = MirSourceAnchor::from(bound.key().source());
        let target = bray_testing::test_mir_target();
        let runtime = target.runtime_abi();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            target,
        );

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

        Fixture { builder, source, entry, completed, panicked, cancelled, report, primary }
    }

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
        let Fixture { mut builder, source, entry, panicked, report, primary, .. } = fixture();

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
    fn the_propagated_report_rests_in_the_outcome_while_it_may_be_live() {
        let Fixture { builder, entry, completed, panicked, primary, .. } = fixture();

        let unit = builder.finish(entry);
        let resident = resident_report(&unit, |_| true).expect("the panic route propagates one slot");

        assert_eq!(resident.storage(), primary.storage());
        assert!(resident.may_be_live(panicked));
        assert!(!resident.may_be_live(entry));
        assert!(!resident.may_be_live(completed));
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

        assert!(resident_report(&unit, |_| true).is_none());
        assert!(resident_report(&fixture().builder.finish(entry), |_| false).is_none());
    }

    /// Adds a cancellation that propagates a report carried by a block parameter.
    fn carried_cancellation(
        carried: impl FnOnce(&mut MirUnitBuilder, MirPlace) -> MirOperand,
    ) -> (MirUnit, MirPlace) {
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

        assert!(resident_report(&unit, |_| true).is_some());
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

        let resident = resident_report(&unit, |_| true).expect("the panic slot can rest in the outcome");

        assert_eq!(resident.storage(), primary.storage());
    }

    /// Adds a block that constructs a report and hands it to `finish`.
    fn constructed(
        finish: impl FnOnce(&mut MirUnitBuilder, MirBlockId, MirOperand, &MirPlace),
    ) -> (MirUnit, bray_ir::MirOperationId, MirBlockId, MirPlace) {
        let Fixture { mut builder, source, entry, primary, .. } = fixture();

        let block = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let construction = builder
            .push_operation(
                block,
                source,
                MirOperationKind::PanicReport(bray_ir::MirPanicCause::Assertion(None)),
                Some(primary.ty()),
            )
            .expect("fixture operation must fit its identity space");

        let report = MirOperand::Value(
            construction
                .result()
                .expect("report construction publishes its report"),
        );

        finish(&mut builder, block, report, &primary);

        (builder.finish(entry), construction.operation(), block, primary)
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

        let resident = resident_report(&unit, |_| true).expect("the panic slot can rest in the outcome");

        assert_eq!(resident.storage(), primary.storage());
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
