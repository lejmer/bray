//! Finds cleanup shields that no shielded operation can observe.

use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{
    MirBlockId, MirCallTarget, MirOperationId, MirOperationKind, MirTerminatorKind, MirUnit,
};
use bray_runtime_interface::RuntimeAbiRole;

/// Returns shield entries and exits that can be omitted because every operation they shield
/// runs only cancellation-free lifecycles and local data movement.
///
/// A shield only delays observation of current-run cancellation. When nothing between an entry
/// and its exits can observe cancellation, the shield has no observable effect. Entries and exits
/// form groups through shared exits, and a group is omitted only when every entry qualifies, so
/// the shield depth stays balanced on every path.
pub(super) fn unobservable_shields(
    unit: &MirUnit,
    cancellation_free: impl Fn(MirOperationId) -> bool,
) -> BTreeSet<MirOperationId> {
    let mut entries = BTreeMap::<MirOperationId, (BTreeSet<MirOperationId>, bool)>::new();

    for (id, block) in unit.blocks_with_ids() {
        for (position, operation) in block.operations().iter().enumerate() {
            if shield_role(unit, *operation) == Some(RuntimeAbiRole::CleanupShieldEnter) {
                entries.insert(
                    *operation,
                    shielded_exits(unit, id, position + 1, &cancellation_free),
                );
            }
        }
    }

    let mut exit_entries = BTreeMap::<MirOperationId, Vec<MirOperationId>>::new();

    for (entry, (exits, _)) in &entries {
        for exit in exits {
            exit_entries.entry(*exit).or_default().push(*entry);
        }
    }

    let mut omitted = BTreeSet::new();
    let mut visited = BTreeSet::new();

    for start in entries.keys() {
        if !visited.insert(*start) {
            continue;
        }

        // Collect the group of entries connected through shared exits.
        let mut group = vec![*start];
        let mut exits = BTreeSet::new();
        let mut pending = vec![*start];

        while let Some(entry) = pending.pop() {
            for exit in &entries[&entry].0 {
                if exits.insert(*exit) {
                    for other in &exit_entries[exit] {
                        if visited.insert(*other) {
                            group.push(*other);
                            pending.push(*other);
                        }
                    }
                }
            }
        }

        if group.iter().all(|entry| entries[entry].1) {
            omitted.extend(group);
            omitted.extend(exits);
        }
    }

    omitted
}

/// Follows every path from an entry to the exits that end it. Paths continue past observable
/// steps, so grouping sees each entry that shares an exit. The flag reports whether no path may
/// observe cancellation or leave the shielded region by another route.
fn shielded_exits(
    unit: &MirUnit,
    block: MirBlockId,
    position: usize,
    cancellation_free: &impl Fn(MirOperationId) -> bool,
) -> (BTreeSet<MirOperationId>, bool) {
    let mut exits = BTreeSet::new();
    let mut unobservable = true;
    let mut pending = vec![(block, position)];
    let mut visited = BTreeSet::new();

    'paths: while let Some((id, start)) = pending.pop() {
        if start == 0 && !visited.insert(id) {
            continue;
        }

        let current = unit.block(id).expect("checked MIR edge retains its target");

        for operation in &current.operations()[start..] {
            if shield_role(unit, *operation) == Some(RuntimeAbiRole::CleanupShieldLeave) {
                exits.insert(*operation);

                continue 'paths;
            }

            let kind = unit
                .operation(*operation)
                .expect("MIR block retains its operations")
                .kind();

            // A nested entry is a call like any other, so it is never local.
            unobservable &= match kind {
                MirOperationKind::Store { .. }
                | MirOperationKind::Borrow { .. }
                | MirOperationKind::Unary { .. }
                | MirOperationKind::Binary { .. }
                | MirOperationKind::Aggregate(_)
                | MirOperationKind::Construct(_)
                | MirOperationKind::NumericConversion { .. }
                | MirOperationKind::NullableQuery(_)
                | MirOperationKind::PatternProjection { .. }
                | MirOperationKind::SuppressReport { .. } => true,
                MirOperationKind::Quiesce { .. }
                | MirOperationKind::ReleaseBuffer { .. }
                | MirOperationKind::Destroy { .. }
                | MirOperationKind::Cleanup { .. } => cancellation_free(*operation),
                _ => false,
            };
        }

        let terminator = current.terminator().kind();

        unobservable &= matches!(
            terminator,
            MirTerminatorKind::Goto(_)
                | MirTerminatorKind::Branch { .. }
                | MirTerminatorKind::PatternBranch { .. }
                | MirTerminatorKind::Switch { .. }
                | MirTerminatorKind::BeginCleanup(_)
                | MirTerminatorKind::ContinueCleanup(_)
                // A shielded failure route continues into its cleanup without observing cancellation.
                | MirTerminatorKind::Panic { .. }
                | MirTerminatorKind::CancelCurrentRun { .. }
                | MirTerminatorKind::Unreachable
        );

        terminator.for_each_successor(|successor| pending.push((successor, 0)));
    }

    // A loop back into the entry block would enter the shield again before leaving it.
    (exits, unobservable && !visited.contains(&block))
}

fn shield_role(unit: &MirUnit, operation: MirOperationId) -> Option<RuntimeAbiRole> {
    let MirOperationKind::Call(call) = unit
        .operation(operation)
        .expect("MIR block retains its operations")
        .kind()
    else {
        return None;
    };

    match call.target() {
        MirCallTarget::Runtime(runtime)
            if matches!(
                runtime.role(),
                RuntimeAbiRole::CleanupShieldEnter | RuntimeAbiRole::CleanupShieldLeave
            ) =>
        {
            Some(runtime.role())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_bound_tree::BoundCallResult;
    use bray_ir::{
        MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirCleanupPhase, MirEdge,
        MirOperationId, MirOperationKind, MirPlace, MirRuntimeReference, MirSourceAnchor,
        MirStorageKind, MirTerminatorKind, MirUnit, MirUnitBuilder, MirUnitKind,
    };
    use bray_runtime_interface::RuntimeAbiRole;

    use super::unobservable_shields;

    struct Fixture {
        builder: MirUnitBuilder,
        source: MirSourceAnchor,
        place: MirPlace,
    }

    fn fixture() -> Fixture {
        let bound = bray_testing::test_bound_unit(613);
        let source = MirSourceAnchor::from(bound.key().source());
        let target = bray_testing::test_mir_target();

        let mut builder = MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            bound.identity(),
            MirUnitKind::Synchronous,
            target,
        );

        let ty = bray_testing::test_mir_type();

        let storage = builder
            .push_storage(source.clone(), MirStorageKind::Temporary, ty)
            .expect("fixture storage must fit its identity space");

        Fixture {
            builder,
            source,
            place: MirPlace::new(storage, [], ty),
        }
    }

    impl Fixture {
        fn block(&mut self) -> MirBlockId {
            self.builder
                .push_block(self.source.clone(), MirBlockKind::Ordinary)
                .expect("fixture block must fit its identity space")
        }

        fn shield(&mut self, block: MirBlockId, role: RuntimeAbiRole) -> MirOperationId {
            let runtime = self.builder.target().runtime_abi();

            self.push(
                block,
                MirOperationKind::Call(MirCall::protocol(
                    MirCallTarget::Runtime(MirRuntimeReference::new(role, runtime)),
                    BoundCallResult::Immediate(bray_testing::test_mir_type()),
                    [],
                    [],
                )),
            )
        }

        fn cleanup(&mut self, block: MirBlockId) -> MirOperationId {
            let place = self.place.clone();

            self.push(
                block,
                MirOperationKind::Cleanup {
                    collection: None,
                    phase: MirCleanupPhase::LifecycleResolution,
                    place,
                },
            )
        }

        fn push(&mut self, block: MirBlockId, operation: MirOperationKind) -> MirOperationId {
            self.builder
                .push_operation(block, self.source.clone(), operation, None)
                .expect("fixture operation must fit its identity space")
                .operation()
        }

        fn end(&mut self, block: MirBlockId, terminator: MirTerminatorKind) {
            self.builder.set_terminator(block, self.source.clone(), terminator);
        }

        fn finish(self, entry: MirBlockId) -> MirUnit {
            self.builder.finish(entry)
        }
    }

    fn returned() -> MirTerminatorKind {
        MirTerminatorKind::Return {
            value: None,
            report: None,
        }
    }

    /// Shields one cleanup in the entry block and leaves the shield in a joined block.
    fn shielded_cleanup() -> (MirUnit, [MirOperationId; 3]) {
        let mut fixture = fixture();
        let entry = fixture.block();
        let join = fixture.block();

        let enter = fixture.shield(entry, RuntimeAbiRole::CleanupShieldEnter);
        let cleanup = fixture.cleanup(entry);

        fixture.end(entry, MirTerminatorKind::Goto(MirEdge::new(join, [])));

        let leave = fixture.shield(join, RuntimeAbiRole::CleanupShieldLeave);

        fixture.end(join, returned());

        (fixture.finish(entry), [enter, cleanup, leave])
    }

    #[test]
    fn shields_around_cancellation_free_cleanup_are_unobservable() {
        let (unit, [enter, cleanup, leave]) = shielded_cleanup();

        assert_eq!(
            unobservable_shields(&unit, |operation| operation == cleanup),
            BTreeSet::from([enter, leave])
        );
    }

    #[test]
    fn shields_around_cleanup_that_may_cancel_remain() {
        let (unit, _) = shielded_cleanup();

        assert!(unobservable_shields(&unit, |_| false).is_empty());
    }

    #[test]
    fn shields_sharing_an_exit_remain_unless_every_entry_qualifies() {
        let mut fixture = fixture();
        let entry = fixture.block();

        let [first, second, join] = std::array::from_fn(|_| fixture.block());

        let condition = bray_ir::MirOperand::Immediate {
            value: bray_ir::MirImmediateValue::Boolean(true),
            ty: bray_testing::test_mir_type(),
        };

        fixture.end(
            entry,
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(first, []),
                else_edge: MirEdge::new(second, []),
            },
        );

        let mut cleanups = Vec::new();

        for branch in [first, second] {
            fixture.shield(branch, RuntimeAbiRole::CleanupShieldEnter);
            cleanups.push(fixture.cleanup(branch));
            fixture.end(branch, MirTerminatorKind::Goto(MirEdge::new(join, [])));
        }

        fixture.shield(join, RuntimeAbiRole::CleanupShieldLeave);
        fixture.end(join, returned());

        let unit = fixture.finish(entry);

        assert_eq!(unobservable_shields(&unit, |_| true).len(), 3);
        assert!(unobservable_shields(&unit, |operation| operation == cleanups[0]).is_empty());
    }

    #[test]
    fn shields_whose_region_leaves_the_unit_remain() {
        let mut fixture = fixture();
        let entry = fixture.block();

        fixture.shield(entry, RuntimeAbiRole::CleanupShieldEnter);
        fixture.cleanup(entry);
        fixture.end(entry, returned());

        let unit = fixture.finish(entry);

        assert!(unobservable_shields(&unit, |_| true).is_empty());
    }
}
