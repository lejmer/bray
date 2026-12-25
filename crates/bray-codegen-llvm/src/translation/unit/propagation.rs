use std::collections::BTreeMap;

use bray_ir::{
    MirCallReportEdge, MirEdge, MirOperand, MirOperationKind, MirPlace, MirStorageId, MirStorageKind, MirStoreKind,
    MirTerminatorKind, MirUnit,
};

/// Returns whether the caller receives the report of a panicked call without any other work.
pub(super) fn direct_panic_propagation(unit: &MirUnit, edge: &MirCallReportEdge) -> bool {
    matches!(
        propagated_call_report(unit, edge),
        Some((MirTerminatorKind::PropagatePanic { report: propagated, .. }, report)) if propagated == &report
    )
}

/// Returns whether the caller receives the report of a cancelled call without any other work.
pub(super) fn direct_cancellation_propagation(unit: &MirUnit, edge: &MirCallReportEdge) -> bool {
    matches!(
        propagated_call_report(unit, edge),
        Some((MirTerminatorKind::PropagateCancellation { report: propagated, .. }, report)) if propagated == &report
    )
}

/// Returns whether a panic terminator reaches the caller through empty cleanup.
pub(super) fn direct_panic(unit: &MirUnit, terminator: &MirTerminatorKind) -> bool {
    let MirTerminatorKind::Panic { report, cleanup } = terminator else {
        return false;
    };

    matches!(
        empty_route(unit, cleanup.edge(), report.clone()),
        Some((MirTerminatorKind::PropagatePanic { report: propagated, .. }, report)) if propagated == &report
    )
}

fn propagated_call_report<'unit>(
    unit: &'unit MirUnit,
    edge: &'unit MirCallReportEdge,
) -> Option<(&'unit MirTerminatorKind, MirOperand)> {
    edge.report()
        .projections()
        .is_empty()
        .then(|| empty_route(unit, edge.edge(), MirOperand::Move(edge.report().clone())))
        .flatten()
}

/// Follows a failure route that performs no work. Returns the terminator that ends it, and the operand that names the
/// report there.
///
/// Routes that share their cleanup move their reports into one temporary. They select their exit with a constant, which a
/// switch reads after the cleanup.
fn empty_route<'unit>(
    unit: &'unit MirUnit,
    mut edge: &'unit MirEdge,
    mut report: MirOperand,
) -> Option<(&'unit MirTerminatorKind, MirOperand)> {
    let mut selected = BTreeMap::new();

    // A route without work that enters a block twice never ends.
    for _ in unit.blocks() {
        let block = unit.block(edge.target())?;

        match (edge.arguments(), block.parameters()) {
            ([], []) => {}
            ([argument], [parameter]) if argument == &report => report = MirOperand::Value(*parameter),
            _ => return None,
        }

        for operation in block.operations() {
            let operation = unit.operation(*operation).expect("MIR block retains its operations");

            if let Some(place) = moved_report(unit, operation.kind(), &report) {
                report = MirOperand::Move(place.clone());

                continue;
            }

            let (storage, value) = selected_exit(unit, operation.kind(), &report)?;

            selected.insert(storage, value);
        }

        edge = match block.terminator().kind() {
            MirTerminatorKind::Panic { report: raised, cleanup } if raised == &report => cleanup.edge(),
            MirTerminatorKind::CancelCurrentRun { cleanup }
            | MirTerminatorKind::BeginCleanup(cleanup)
            | MirTerminatorKind::ContinueCleanup(cleanup) => cleanup.edge(),
            MirTerminatorKind::Goto(edge) => edge,
            MirTerminatorKind::Switch {
                discriminant: MirOperand::Copy(place) | MirOperand::Move(place),
                cases,
                otherwise,
            } if place.projections().is_empty() => {
                let value = selected.get(&place.storage())?;

                cases
                    .iter()
                    .find(|case| case.value() == *value)
                    .map_or(otherwise, |case| case.edge())
            }
            terminator @ (MirTerminatorKind::PropagatePanic { .. }
            | MirTerminatorKind::PropagateCancellation { .. }) => {
                return Some((terminator, report));
            }
            _ => return None,
        };
    }

    None
}

/// Returns the temporary that receives the report, when an operation only moves it there.
fn moved_report<'unit>(
    unit: &MirUnit,
    operation: &'unit MirOperationKind,
    report: &MirOperand,
) -> Option<&'unit MirPlace> {
    match operation {
        MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, value }
            if value == report && is_whole_temporary(unit, destination) =>
        {
            Some(destination)
        }
        _ => None,
    }
}

/// Returns the exit that an operation selects, when it does nothing else.
fn selected_exit(
    unit: &MirUnit,
    operation: &MirOperationKind,
    report: &MirOperand,
) -> Option<(MirStorageId, bray_symbols::ConstantValueId)> {
    let MirOperationKind::Store {
        destination,
        value: MirOperand::Constant { value, .. },
        ..
    } = operation
    else {
        return None;
    };

    let storage = destination.storage();
    let holds_report = matches!(report, MirOperand::Move(held) if held.storage() == storage);

    (is_whole_temporary(unit, destination) && !holds_report).then_some((storage, *value))
}

/// Whether only the unit itself can read the place. A route without work ends the unit, so nothing reads it afterwards.
fn is_whole_temporary(unit: &MirUnit, place: &MirPlace) -> bool {
    place.projections().is_empty()
        && unit
            .storage(place.storage())
            .is_some_and(|storage| matches!(storage.kind(), MirStorageKind::Temporary))
}

#[cfg(test)]
mod tests {
    use bray_ir::{
        MirBlockKind, MirCallReportEdge, MirCleanupEdge, MirCleanupPhase, MirEdge, MirOperand, MirOperationKind,
        MirPlace, MirRuntimeReference, MirStorageKind, MirStoreKind, MirSwitchCase, MirTerminatorKind,
    };
    use bray_runtime_interface::RuntimeAbiRole;
    use bray_symbols::{ConstantValueData, ConstantValueKind, SemanticValueStore, TypeData};

    use super::super::forwarding::fixture::{Fixture, fixture};
    use super::direct_panic_propagation;

    /// A panic whose cleanup is shared with other exits, and selects the exit at `selected` afterwards. Only the first
    /// of the two exits propagates the panic.
    fn shared_cleanup_is_direct(selected: usize, kind: MirStorageKind) -> bool {
        let Fixture { mut builder, source, entry, completed, report, .. } = fixture();
        let store = SemanticValueStore::try_new().expect("test semantic value store must be available");
        let ty = store.intern_type(TypeData::Error).expect("fixture type must be valid");

        let exits = [false, true].map(|value| {
            store
                .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(value)))
                .expect("fixture constant must be valid")
        });

        let [raised, broadcast, resolution, propagated] = [
            MirBlockKind::Ordinary,
            MirBlockKind::CleanupBroadcast,
            MirBlockKind::LifecycleResolution,
            MirBlockKind::Ordinary,
        ]
        .map(|kind| {
            builder
                .push_block(source.clone(), kind)
                .expect("fixture block must fit its identity space")
        });

        let exit = builder
            .push_storage(source.clone(), kind, ty)
            .expect("fixture storage must fit its identity space");

        let exit = MirPlace::new(exit, [], ty);

        builder
            .push_operation(
                raised,
                source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: exit.clone(),
                    value: MirOperand::Constant { value: exits[selected], ty },
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        let cleanup = |phase, target| MirCleanupEdge::new(phase, MirEdge::new(target, []));
        let runtime = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, builder.target().runtime_abi());

        let terminators = [
            (
                raised,
                MirTerminatorKind::Panic {
                    report: MirOperand::Move(report.clone()),
                    cleanup: cleanup(MirCleanupPhase::TaskCancellation, broadcast),
                },
            ),
            (
                broadcast,
                MirTerminatorKind::ContinueCleanup(cleanup(MirCleanupPhase::LifecycleResolution, resolution)),
            ),
            (
                resolution,
                MirTerminatorKind::Switch {
                    discriminant: MirOperand::Copy(exit),
                    cases: [MirSwitchCase::new(exits[0], MirEdge::new(propagated, []))].into(),
                    otherwise: MirEdge::new(completed, []),
                },
            ),
            (
                propagated,
                MirTerminatorKind::PropagatePanic { report: MirOperand::Move(report.clone()), runtime },
            ),
        ];

        for (block, terminator) in terminators {
            builder.set_terminator(block, source.clone(), terminator);
        }

        direct_panic_propagation(
            &builder.finish(entry),
            &MirCallReportEdge::new(MirEdge::new(raised, []), report),
        )
    }

    #[test]
    fn a_panic_follows_the_exit_that_it_selects_through_shared_cleanup() {
        assert!(shared_cleanup_is_direct(0, MirStorageKind::Temporary));
        assert!(!shared_cleanup_is_direct(1, MirStorageKind::Temporary));
    }

    #[test]
    fn a_store_outside_of_the_temporaries_keeps_its_route() {
        assert!(!shared_cleanup_is_direct(0, MirStorageKind::Return));
    }

    /// A route that moves the report into a storage of the given kind, and propagates it from there.
    fn moved_report_is_direct(kind: MirStorageKind) -> bool {
        let Fixture { mut builder, source, entry, report, .. } = fixture();

        let route = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let storage = builder
            .push_storage(source.clone(), kind, report.ty())
            .expect("fixture storage must fit its identity space");

        let shared = MirPlace::new(storage, [], report.ty());

        builder
            .push_operation(
                route,
                source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: shared.clone(),
                    value: MirOperand::Move(report.clone()),
                },
                None,
            )
            .expect("fixture operation must fit its identity space");

        let runtime = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, builder.target().runtime_abi());

        builder.set_terminator(
            route,
            source,
            MirTerminatorKind::PropagatePanic { report: MirOperand::Move(shared), runtime },
        );

        direct_panic_propagation(&builder.finish(entry), &MirCallReportEdge::new(MirEdge::new(route, []), report))
    }

    #[test]
    fn a_report_that_only_moves_into_a_temporary_goes_straight_to_the_caller() {
        assert!(moved_report_is_direct(MirStorageKind::Temporary));
        assert!(!moved_report_is_direct(MirStorageKind::Return));
    }
}
