//! Where control goes while a body keeps a property.

use std::collections::{BTreeMap, BTreeSet};

use bray_base::strongly_connected_components;
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirCall, MirCleanupReport, MirOperand, MirOperationId, MirOperationKind, MirPlace,
    MirProjection, MirStorageId, MirTaskTerminalState, MirTerminatorKind, MirUnit, MirValueId, possible_routes,
};
use bray_symbols::BorrowKind;

use super::model::{Cycle, PromisedEffect};
use super::scan::PromiseScan;
use crate::flow::terms::BodyTerms;
use crate::flow::writes::WriteSet;

/// Returns the terminators that lose a route because only some ends of values can fail, which `reporting_ends` names. An
/// end of a place that holds no value there does nothing.
pub(in crate::flow) fn taken_routes(
    unit: &MirUnit,
    terms: &BodyTerms<'_>,
    reporting_ends: &BTreeSet<MirOperationId>,
) -> BTreeMap<MirBlockId, MirTerminatorKind> {
    possible_routes(unit, &|id, kind| {
        let reports = reporting_ends.contains(&id) && !terms.is_idle(id);

        if kind.ended_type().is_some() && !reports {
            MirCleanupReport::Nothing
        } else {
            MirCleanupReport::Failure
        }
    })
}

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
                PromisedEffect::Total | PromisedEffect::Capacity | PromisedEffect::Constant => {
                    self.for_each_completing_successor(block, visit)
                }
                PromisedEffect::Confined | PromisedEffect::Writes(_) => {
                    self.for_each_possible_successor(block, effect, visit);
                }
            }
        }

        order
    }

    fn for_each_completing_successor(&self, block: MirBlockId, mut visit: impl FnMut(MirBlockId)) {
        match self.terminator(block) {
            MirTerminatorKind::CheckCallOutcome { completed, .. } => visit(completed.target()),
            terminator => terminator.for_each_successor(visit),
        }
    }

    /// Returns the terminator of a block with the routes that it has in a `total` execution.
    fn terminator(&self, block: MirBlockId) -> &MirTerminatorKind {
        self.quiet_routes.get(&block).unwrap_or_else(|| terminator(self.unit, block))
    }

    /// Visits where a block leads in an execution that can fail.
    fn for_each_possible_successor(
        &self,
        block: MirBlockId,
        effect: &PromisedEffect,
        mut visit: impl FnMut(MirBlockId),
    ) {
        let kind = self.routes.get(&block).unwrap_or_else(|| terminator(self.unit, block));

        match kind {
            MirTerminatorKind::CheckCallOutcome { completed, .. } if self.ends_with_total_operation(block, effect) => {
                visit(completed.target());
            }
            kind => kind.for_each_successor(visit),
        }
    }

    /// Whether the last operation of a block, which a check of its outcome follows, never fails in an execution that the
    /// limit speaks of.
    fn ends_with_total_operation(&self, block: MirBlockId, effect: &PromisedEffect) -> bool {
        let block = self.unit.block(block).expect("a reached block belongs to its body");

        block.operations().last().is_some_and(|id| {
            let kind = self.unit.operation(*id).expect("a block lists operations of its body").kind();

            self.operation(*id, kind, &PromisedEffect::Total).is_none()
                && (self.ignores_missing_capacity(effect)
                    || self.operation(*id, kind, &PromisedEffect::Capacity).is_none())
        })
    }

    /// Whether a limit leaves out an execution in which cleanup capacity is missing. The program supplies the capacity for
    /// a static, and what `const` alone implies doesn't cover a call that needs capacity.
    fn ignores_missing_capacity(&self, effect: &PromisedEffect) -> bool {
        self.initializes_static()
            || self.is_constant
                && match effect {
                    PromisedEffect::Writes(permitted) => *permitted == WriteSet::mutable_inputs(),
                    _ => true,
                }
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

    /// Returns the cycles among some blocks of a body.
    pub(super) fn cycles(&self, blocks: &[MirBlockId]) -> Vec<Cycle> {
        let edges = blocks.iter().map(|block| {
            let mut targets = Vec::new();

            self.for_each_completing_successor(*block, |target| targets.push(target));

            (*block, targets)
        });

        cycles_among(&edges.collect())
    }
}

/// Returns the cycles that some edges of a body form.
pub(in crate::flow) fn cycles_among(edges: &Cycle) -> Vec<Cycle> {
    let successors = |block| edges.get(&block).into_iter().flatten().copied();

    strongly_connected_components(edges.keys().copied(), successors)
        .into_iter()
        .map(|members| {
            let inside = members.iter().copied().collect::<BTreeSet<_>>();

            members
                .into_iter()
                .map(|block| {
                    (
                        block,
                        successors(block).filter(|target| inside.contains(target)).collect::<Vec<_>>(),
                    )
                })
                .filter(|(_, targets)| !targets.is_empty())
                .collect::<Cycle>()
        })
        .filter(|cycle| !cycle.is_empty())
        .collect()
}

/// Returns the cursor that a call of its `next` takes an element from, with the operation that lends the cursor to the call.
pub(in crate::flow) fn stepped_cursor<'unit>(
    unit: &'unit MirUnit,
    call: &MirCall,
) -> Option<(MirOperationId, &'unit MirPlace)> {
    let receiver = match call.arguments().first()?.value() {
        MirOperand::Value(receiver) => *receiver,
        MirOperand::Move(place) if place.projections().is_empty() => only_value(unit, place.storage())?,
        _ => return None,
    };

    match defining_operation(unit, receiver)? {
        (borrow, MirOperationKind::Borrow { kind: BorrowKind::Mutable, place }) => Some((borrow, place)),
        _ => None,
    }
}

/// Returns the value that a storage holds for the one operation that uses it.
pub(in crate::flow) fn only_value(unit: &MirUnit, storage: MirStorageId) -> Option<MirValueId> {
    let mut stored = None;
    let mut uses = 0;

    let mut visit = |used, _: &[MirProjection], _| uses += usize::from(used == storage);

    for (_, block) in unit.blocks_with_ids() {
        for id in block.operations() {
            let kind = unit.operation(*id).expect("a block lists operations of its body").kind();

            kind.for_each_place_effect(&mut visit);

            if let MirOperationKind::Store { destination, value: MirOperand::Value(value), .. } = kind
                && destination.storage() == storage
                && destination.projections().is_empty()
            {
                stored = Some(*value);
            }
        }

        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(&mut visit);
        terminator.for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    // The store and the use.
    stored.filter(|_| uses == 2)
}

/// Returns the operation that computes a value.
fn defining_operation(unit: &MirUnit, value: MirValueId) -> Option<(MirOperationId, &MirOperationKind)> {
    unit.operations_with_ids()
        .find(|(_, operation)| operation.result() == Some(value))
        .map(|(id, operation)| (id, operation.kind()))
}

pub(super) fn terminator(unit: &MirUnit, block: MirBlockId) -> &MirTerminatorKind {
    unit.block(block)
        .expect("a reached block belongs to its body")
        .terminator()
        .kind()
}

/// Returns the block where the execution that a body promises something about starts. An async body first looks for a
/// cancellation that arrived before it, and then a body can check what it asserts, which its promises don't cover either.
pub(super) fn start(unit: &MirUnit) -> MirBlockId {
    let entry = unit.block(unit.entry()).expect("a body has an entry");

    let observes = entry.operations().last().is_some_and(|last| {
        matches!(
            unit.operation(*last).expect("a block lists operations of its body").kind(),
            MirOperationKind::Async(MirAsyncOperation::ObserveFrameCancellation)
        )
    });

    let mut start = match entry.terminator().kind() {
        MirTerminatorKind::Branch { else_edge, .. } if observes => else_edge.target(),
        _ => unit.entry(),
    };

    while let Some(checked) = unit.after_entry_check(start) {
        start = checked.target();
    }

    start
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
