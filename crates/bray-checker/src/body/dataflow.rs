use std::collections::BTreeSet;

use bray_ir::{MirBlock, MirBlockId, MirOperation, MirOperationId, MirSuccessor, MirTerminatorKind, MirUnit};

use super::facts::{BodyFacts, block_index};

/// One forward analysis over a body's control flow.
///
/// The state at a block's entry joins the states of every edge that reaches it. A join must be monotone over a finite
/// domain, so the solver converges by height without widening. A broadcast block starts with the states in which the
/// frame can be suspended. The cleanup of a destructor's receiver starts with the state its hand-off leaves.
pub trait ForwardAnalysis {
    /// What the analysis knows at one point of the body.
    type State: Clone;

    /// Returns the state of a point no path has reached yet.
    fn unreached(&self) -> Self::State;

    /// Returns the state at the body's entry.
    fn entry(&self) -> Self::State;

    /// Applies one operation.
    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation);

    /// Applies what the terminator of `block` does before it selects a successor.
    fn apply_terminator(&self, state: &mut Self::State, block: MirBlockId, terminator: &MirTerminatorKind);

    /// Applies what happens only on the edge from `block` to one successor.
    fn apply_edge(&self, state: &mut Self::State, block: MirBlockId, successor: &MirSuccessor<'_>);

    /// Joins a state that reaches the entry of `block` and returns whether `state` changed.
    fn join(&self, state: &mut Self::State, block: MirBlockId, incoming: &Self::State) -> bool;
}

/// One backward analysis over a body's control flow.
///
/// The state where a block leaves joins the states of every edge it can take. Each transfer turns the state after a
/// step into the state before it. Where the frame can suspend, what its broadcast block needs is needed as well. The
/// same convergence rules as for forward analyses apply.
pub trait BackwardAnalysis {
    /// What the analysis knows at one point of the body.
    type State: Clone;

    /// Returns the state of a point no path has reached yet.
    fn unreached(&self) -> Self::State;

    /// Returns the state after a terminator that leaves the body.
    fn exit(&self) -> Self::State;

    /// Turns the state after an operation into the state before it.
    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation);

    /// Turns the state after a terminator selects its successor into the state before the terminator.
    fn apply_terminator(&self, state: &mut Self::State, terminator: &MirTerminatorKind);

    /// Turns the state at a successor's entry into the state before the edge to it.
    fn apply_edge(&self, state: &mut Self::State, successor: &MirSuccessor<'_>);

    /// Joins an incoming state and returns whether `state` changed.
    fn join(&self, state: &mut Self::State, incoming: &Self::State) -> bool;
}

/// A point of a body: before one of its operations, or before a block's terminator.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BodyLocation {
    /// Before an operation runs.
    Operation(MirOperationId),
    /// Before the block's terminator runs.
    Terminator(MirBlockId),
}

/// The state of a solved forward analysis at every block entry.
///
/// States inside a block are replayed from its entry on demand instead of being stored.
#[derive(Clone, Debug)]
pub struct ForwardResults<S> {
    entries: Box<[S]>,
}

impl<S: Clone> ForwardResults<S> {
    /// Keeps the state at every block's entry, in the order of the blocks.
    pub(super) const fn new(entries: Box<[S]>) -> Self {
        Self { entries }
    }

    /// Returns the state at a block's entry.
    pub fn entry(&self, block: MirBlockId) -> &S {
        &self.entries[block_index(block)]
    }

    /// Visits the state before each operation of a block and before its terminator.
    pub fn replay<A: ForwardAnalysis<State = S>>(
        &self,
        analysis: &A,
        unit: &MirUnit,
        block: MirBlockId,
        mut visit: impl FnMut(BodyLocation, &S),
    ) {
        let mut state = self.entry(block).clone();

        for operation in body_block(unit, block).operations() {
            visit(BodyLocation::Operation(*operation), &state);

            analysis.apply_operation(&mut state, *operation, body_operation(unit, *operation));
        }

        visit(BodyLocation::Terminator(block), &state);
    }
}

/// The state of a solved backward analysis at every block entry.
///
/// States inside a block are replayed from the block's successors on demand instead of being stored.
#[derive(Clone, Debug)]
pub struct BackwardResults<S> {
    entries: Box<[S]>,
}

impl<S: Clone> BackwardResults<S> {
    /// Returns the state at a block's entry.
    pub fn entry(&self, block: MirBlockId) -> &S {
        &self.entries[block_index(block)]
    }

    /// Visits the state before a block's terminator and before each of its operations, from the last to the first.
    pub fn replay<A: BackwardAnalysis<State = S>>(
        &self,
        analysis: &A,
        unit: &MirUnit,
        facts: &BodyFacts,
        block: MirBlockId,
        visit: impl FnMut(BodyLocation, &S),
    ) {
        visit_backward(unit, facts, analysis, &self.entries, block, visit);
    }
}

/// Solves a forward analysis over the blocks the body's entry reaches.
///
/// The worklist always takes the earliest pending block in reverse postorder, so the result and the work done are the
/// same on every run.
pub fn solve_forward<A: ForwardAnalysis>(unit: &MirUnit, facts: &BodyFacts, analysis: &A) -> ForwardResults<A::State> {
    let mut entries = vec![analysis.unreached(); unit.blocks().len()].into_boxed_slice();
    let mut pending = BTreeSet::from([0]);

    entries[block_index(unit.entry())] = analysis.entry();

    // The first state to reach a block may join without a change, such as one with no loans yet.
    let mut reached = vec![false; unit.blocks().len()].into_boxed_slice();

    reached[block_index(unit.entry())] = true;

    while let Some(position) = pending.pop_first() {
        let block = facts.order()[position];
        let state = entries[block_index(block)].clone();

        leave_block(unit, facts, analysis, block, state, |target, incoming| {
            let first = !std::mem::replace(&mut reached[block_index(target)], true);

            if analysis.join(&mut entries[block_index(target)], target, incoming) || first {
                pending.insert(reachable_position(facts, target));
            }
        });
    }

    ForwardResults { entries }
}

/// Applies a block to the state at its entry and visits the state on every way out of it, with the block it leads to.
pub(super) fn leave_block<A: ForwardAnalysis>(
    unit: &MirUnit,
    facts: &BodyFacts,
    analysis: &A,
    block: MirBlockId,
    mut state: A::State,
    mut enter: impl FnMut(MirBlockId, &A::State),
) {
    let block_data = body_block(unit, block);

    for run in block_data
        .operations()
        .chunk_by(|left, right| share_broadcast(facts, *left, *right))
    {
        let broadcast = facts.broadcast(BodyLocation::Operation(run[0]));

        if let (Some(broadcast), [_, _, ..]) = (broadcast, run) {
            // Elaboration still decides the order of these ends, so each may run while the others have or haven't.
            for operation in run {
                let mut suspended = state.clone();

                analysis.apply_operation(&mut suspended, *operation, body_operation(unit, *operation));
                enter(broadcast, &suspended);
            }
        }

        for operation in run {
            analysis.apply_operation(&mut state, *operation, body_operation(unit, *operation));
        }

        if let Some(broadcast) = broadcast {
            enter(broadcast, &state);
        }
    }

    let terminator = block_data.terminator().kind();

    analysis.apply_terminator(&mut state, block, terminator);

    if let Some(broadcast) = facts.broadcast(BodyLocation::Terminator(block)) {
        enter(broadcast, &state);
    }

    terminator.for_each_successor_edge(|successor| {
        let mut incoming = state.clone();

        analysis.apply_edge(&mut incoming, block, &successor);
        enter(successor.target(), &incoming);
    });

    if let Some(tail) = facts.receiver_tail(block) {
        enter(tail, &state);
    }
}

/// Whether two consecutive operations can suspend the frame with the same broadcast, as the ends of one exit do.
fn share_broadcast(facts: &BodyFacts, left: MirOperationId, right: MirOperationId) -> bool {
    let broadcast = facts.broadcast(BodyLocation::Operation(left));

    broadcast.is_some() && broadcast == facts.broadcast(BodyLocation::Operation(right))
}

/// Solves a backward analysis over the blocks the body's entry reaches.
///
/// The worklist always takes the latest pending block in reverse postorder, so the result and the work done are the
/// same on every run.
pub fn solve_backward<A: BackwardAnalysis>(
    unit: &MirUnit,
    facts: &BodyFacts,
    analysis: &A,
) -> BackwardResults<A::State> {
    let mut entries = vec![analysis.unreached(); unit.blocks().len()].into_boxed_slice();
    let mut pending = (0..facts.order().len()).collect::<BTreeSet<_>>();

    while let Some(position) = pending.pop_last() {
        let block = facts.order()[position];
        let state = visit_backward(unit, facts, analysis, &entries, block, |_, _| {});

        if analysis.join(&mut entries[block_index(block)], &state) {
            pending.extend(
                facts
                    .predecessors(block)
                    .iter()
                    .map(|predecessor| reachable_position(facts, *predecessor)),
            );
        }
    }

    BackwardResults { entries }
}

/// Visits the state before a block's terminator and before each of its operations, from the last to the first, and
/// returns the state at the block's entry.
fn visit_backward<A: BackwardAnalysis>(
    unit: &MirUnit,
    facts: &BodyFacts,
    analysis: &A,
    entries: &[A::State],
    block: MirBlockId,
    mut visit: impl FnMut(BodyLocation, &A::State),
) -> A::State {
    let block_data = body_block(unit, block);
    let mut state = leaving_state(unit, facts, analysis, block, entries);

    let suspend = |state: &mut A::State, location| {
        if let Some(broadcast) = facts.broadcast(location) {
            analysis.join(state, &entries[block_index(broadcast)]);
        }
    };

    let terminator = BodyLocation::Terminator(block);

    suspend(&mut state, terminator);
    analysis.apply_terminator(&mut state, block_data.terminator().kind());
    visit(terminator, &state);

    for operation in block_data.operations().iter().rev() {
        let location = BodyLocation::Operation(*operation);

        analysis.apply_operation(&mut state, *operation, body_operation(unit, *operation));
        suspend(&mut state, location);
        visit(location, &state);
    }

    state
}

/// Joins the states of every edge a block can take, or returns the exit state when it leaves the body.
fn leaving_state<A: BackwardAnalysis>(
    unit: &MirUnit,
    facts: &BodyFacts,
    analysis: &A,
    block: MirBlockId,
    entries: &[A::State],
) -> A::State {
    if let Some(tail) = facts.receiver_tail(block) {
        return entries[block_index(tail)].clone();
    }

    let mut state = None;

    body_block(unit, block)
        .terminator()
        .kind()
        .for_each_successor_edge(|successor| {
            let mut incoming = entries[block_index(successor.target())].clone();

            analysis.apply_edge(&mut incoming, &successor);

            match &mut state {
                Some(state) => {
                    analysis.join(state, &incoming);
                }
                None => state = Some(incoming),
            }
        });

    state.unwrap_or_else(|| analysis.exit())
}

fn reachable_position(facts: &BodyFacts, block: MirBlockId) -> usize {
    facts
        .position(block)
        .unwrap_or_else(|| panic!("{block:?} is adjacent to a reachable block, so it is reachable"))
}

pub(in crate::body) fn body_block(unit: &MirUnit, block: MirBlockId) -> &MirBlock {
    unit.block(block).unwrap_or_else(|| panic!("{block:?} belongs to its body"))
}

pub(in crate::body) fn body_operation(unit: &MirUnit, operation: MirOperationId) -> &MirOperation {
    unit.operation(operation)
        .unwrap_or_else(|| panic!("MIR block lists missing operation {operation:?}"))
}
