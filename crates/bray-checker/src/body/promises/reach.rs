//! Where control goes while a body keeps a property.

use std::collections::BTreeSet;

use bray_base::strongly_connected_components;
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirOperationKind, MirPlaceEffect, MirProjection, MirTaskTerminalState,
    MirTerminatorKind, MirUnit,
};
use bray_symbols::BorrowKind;

use super::model::{Cycle, PromisedEffect};
use super::scan::PromiseScan;
use crate::body::loans::is_behind_reference;
use crate::body::terms::changes;

impl PromiseScan<'_> {
    /// Returns the blocks where an execution that keeps a limit so far can be, in the order in which they are found.
    pub(super) fn reached_blocks(&self, effect: &PromisedEffect) -> Vec<MirBlockId> {
        let mut reached = BTreeSet::from([self.start]);
        let mut order = vec![self.start];
        let mut next = 0;

        while let Some(block) = order.get(next).copied() {
            next += 1;

            let visit = |target| {
                if reached.insert(target) {
                    order.push(target);
                }
            };

            match effect {
                // A call that promises to be `total` never fails, and one that doesn't is a breach of its own. The same
                // goes for a call to a `const` function.
                PromisedEffect::Total | PromisedEffect::Constant => self.for_each_completing_successor(block, visit),
                PromisedEffect::Confined | PromisedEffect::Writes(_) => {
                    self.for_each_possible_successor(block, visit);
                }
            }
        }

        order
    }

    fn for_each_completing_successor(&self, block: MirBlockId, mut visit: impl FnMut(MirBlockId)) {
        match self.terminator(block) {
            MirTerminatorKind::CheckCallReport { completed, .. }
            | MirTerminatorKind::CheckCallOutcome { completed, .. } => {
                visit(completed.target());
            }
            terminator => terminator.for_each_successor(visit),
        }
    }

    /// Returns the terminator of a block with the routes that it has in a `total` execution.
    fn terminator(&self, block: MirBlockId) -> &MirTerminatorKind {
        self.quiet_routes.get(&block).unwrap_or_else(|| terminator(self.unit, block))
    }

    /// Visits where a block leads in an execution that can fail.
    fn for_each_possible_successor(&self, block: MirBlockId, mut visit: impl FnMut(MirBlockId)) {
        let kind = self.routes.get(&block).unwrap_or_else(|| terminator(self.unit, block));

        match kind {
            MirTerminatorKind::CheckCallReport { completed, .. }
            | MirTerminatorKind::CheckCallOutcome { completed, .. }
                if self.ends_with_total_operation(block) =>
            {
                visit(completed.target());
            }
            kind => kind.for_each_successor(visit),
        }
    }

    /// Whether the last operation of a block, which a check of its outcome follows, never fails.
    fn ends_with_total_operation(&self, block: MirBlockId) -> bool {
        let block = self.unit.block(block).expect("a reached block belongs to its body");

        block.operations().last().is_some_and(|id| {
            let kind = self.unit.operation(*id).expect("a block lists operations of its body").kind();

            self.operation(*id, kind, &PromisedEffect::Total).is_none()
        })
    }

    /// Whether the panic of a block leaves the body. The other panics on the way are breaches of their own.
    pub(super) fn panic_escapes(&self, block: MirBlockId) -> bool {
        let MirTerminatorKind::Panic { cleanup, .. } = self.terminator(block) else {
            panic!("{block:?} ends with a panic");
        };

        let mut reached = BTreeSet::from([cleanup.edge().target()]);
        let mut pending = vec![cleanup.edge().target()];

        while let Some(block) = pending.pop() {
            if publishes_panic(self.unit, block) {
                return true;
            }

            match self.terminator(block) {
                MirTerminatorKind::PropagatePanic { .. } => return true,
                MirTerminatorKind::Panic { .. } => {}
                _ => self.for_each_completing_successor(block, |target| {
                    if reached.insert(target) {
                        pending.push(target);
                    }
                }),
            }
        }

        false
    }

    /// Returns the cycles among some blocks of a body that no range bounds.
    pub(super) fn unbounded_cycles(&self, blocks: &[MirBlockId]) -> Vec<Cycle> {
        let edges = blocks.iter().map(|block| {
            let mut targets = Vec::new();

            self.for_each_completing_successor(*block, |target| targets.push(target));

            (*block, targets)
        });

        remaining_cycles(self.unit, edges.collect())
    }
}

/// Returns the cycles that some edges of a body leave. A range gives a limited number of items, so only the cycles that
/// don't ask one for its next item can go on.
pub(in crate::body) fn remaining_cycles(unit: &MirUnit, edges: Cycle) -> Vec<Cycle> {
    let mut remaining = Vec::new();
    let mut pending = vec![edges];

    while let Some(edges) = pending.pop() {
        let successors = |block| edges.get(&block).into_iter().flatten().copied();

        for members in strongly_connected_components(edges.keys().copied(), successors) {
            let inside = members.iter().copied().collect::<BTreeSet<_>>();

            let mut cycle = members
                .iter()
                .map(|block| {
                    (
                        *block,
                        successors(*block).filter(|target| inside.contains(target)).collect::<Vec<_>>(),
                    )
                })
                .filter(|(_, targets)| !targets.is_empty())
                .collect::<Cycle>();

            if cycle.is_empty() {
                continue;
            }

            let mut is_bounded = false;

            for block in &members {
                let MirTerminatorKind::RangeIterate { exhausted, .. } = terminator(unit, *block) else {
                    continue;
                };

                let targets = cycle.get_mut(block).expect("a block of a cycle leads on");

                if targets.iter().any(|target| *target != exhausted.target())
                    && steps_through_range(unit, *block, &members)
                {
                    targets.retain(|target| *target == exhausted.target());
                    is_bounded = true;
                }
            }

            if is_bounded {
                pending.push(cycle);
            } else {
                remaining.push(cycle);
            }
        }
    }

    remaining
}

/// Whether a block takes the next item of a range that nothing else in its cycle changes.
fn steps_through_range(unit: &MirUnit, block: MirBlockId, cycle: &[MirBlockId]) -> bool {
    let MirTerminatorKind::RangeIterate { cursor, .. } = terminator(unit, block) else {
        return false;
    };

    if is_behind_reference(cursor.projections()) {
        return false;
    }

    let mut is_changed = false;

    let mut visit = |storage, _: &[MirProjection], effect| {
        is_changed |= storage == cursor.storage()
            && (changes(effect)
                || matches!(effect, MirPlaceEffect::Move | MirPlaceEffect::Borrow(BorrowKind::Mutable)));
    };

    for member in cycle {
        let data = unit.block(*member).expect("a cycle has blocks of its body");

        for id in data.operations() {
            let operation = unit.operation(*id).expect("a block lists operations of its body");

            operation.kind().for_each_place_effect(&mut visit);
        }

        let kind = data.terminator().kind();

        if *member != block {
            kind.for_each_place_effect(&mut visit);
        }

        kind.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    !is_changed
}

pub(super) fn terminator(unit: &MirUnit, block: MirBlockId) -> &MirTerminatorKind {
    unit.block(block)
        .expect("a reached block belongs to its body")
        .terminator()
        .kind()
}

/// Returns the block where the execution that a body promises something about starts. An async body first looks for a
/// cancellation that arrived before it, which its promises don't cover.
pub(super) fn start(unit: &MirUnit) -> MirBlockId {
    let entry = unit.block(unit.entry()).expect("a body has an entry");

    let observes = entry.operations().last().is_some_and(|last| {
        matches!(
            unit.operation(*last).expect("a block lists operations of its body").kind(),
            MirOperationKind::Async(MirAsyncOperation::ObserveFrameCancellation)
        )
    });

    match entry.terminator().kind() {
        MirTerminatorKind::Branch { else_edge, .. } if observes => else_edge.target(),
        _ => unit.entry(),
    }
}

/// Whether an async body ends with a panic in a block.
fn publishes_panic(unit: &MirUnit, block: MirBlockId) -> bool {
    let block = unit.block(block).expect("a reached block belongs to its body");

    block.operations().iter().any(|id| {
        matches!(
            unit.operation(*id).expect("a block lists operations of its body").kind(),
            MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
                state: MirTaskTerminalState::Panicked(_),
                ..
            })
        )
    })
}
