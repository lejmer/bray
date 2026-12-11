use std::collections::BTreeSet;

use bray_ir::{MirBlock, MirBlockId, MirOperation, MirOperationId, MirSuccessor, MirTerminatorKind, MirUnit};

use super::facts::{BodyFacts, block_index};

/// One forward analysis over a body's control flow.
///
/// The state at a block's entry joins the states of every edge that reaches it. A join must be monotone over a finite
/// domain, so the solver converges by height without widening.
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
/// step into the state before it. The same convergence rules as for forward analyses apply.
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

    /// Visits the state before each operation of a block and before its terminator, in execution order.
    pub fn replay<A: BackwardAnalysis<State = S>>(
        &self,
        analysis: &A,
        unit: &MirUnit,
        block: MirBlockId,
        mut visit: impl FnMut(BodyLocation, &S),
    ) {
        let block_data = body_block(unit, block);
        let mut state = leaving_state(analysis, block_data, &self.entries);

        analysis.apply_terminator(&mut state, block_data.terminator().kind());

        let mut states = Vec::with_capacity(block_data.operations().len() + 1);

        states.push((BodyLocation::Terminator(block), state.clone()));

        for operation in block_data.operations().iter().rev() {
            analysis.apply_operation(&mut state, *operation, body_operation(unit, *operation));

            states.push((BodyLocation::Operation(*operation), state.clone()));
        }

        for (location, state) in states.iter().rev() {
            visit(*location, state);
        }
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

    while let Some(position) = pending.pop_first() {
        let block = facts.order()[position];
        let block_data = body_block(unit, block);
        let mut state = entries[block_index(block)].clone();

        for operation in block_data.operations() {
            analysis.apply_operation(&mut state, *operation, body_operation(unit, *operation));
        }

        let terminator = block_data.terminator().kind();

        analysis.apply_terminator(&mut state, block, terminator);

        terminator.for_each_successor_edge(|successor| {
            let mut incoming = state.clone();

            analysis.apply_edge(&mut incoming, block, &successor);

            if analysis.join(&mut entries[block_index(successor.target())], successor.target(), &incoming) {
                pending.insert(reachable_position(facts, successor.target()));
            }
        });
    }

    ForwardResults { entries }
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
        let block_data = body_block(unit, block);
        let mut state = leaving_state(analysis, block_data, &entries);

        analysis.apply_terminator(&mut state, block_data.terminator().kind());

        for operation in block_data.operations().iter().rev() {
            analysis.apply_operation(&mut state, *operation, body_operation(unit, *operation));
        }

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

/// Joins the states of every edge a block can take, or returns the exit state when it leaves the body.
fn leaving_state<A: BackwardAnalysis>(analysis: &A, block: &MirBlock, entries: &[A::State]) -> A::State {
    let mut state = None;

    block.terminator().kind().for_each_successor_edge(|successor| {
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

fn body_block(unit: &MirUnit, block: MirBlockId) -> &MirBlock {
    unit.block(block).unwrap_or_else(|| panic!("{block:?} belongs to its body"))
}

fn body_operation(unit: &MirUnit, operation: MirOperationId) -> &MirOperation {
    unit.operation(operation)
        .unwrap_or_else(|| panic!("MIR block lists missing operation {operation:?}"))
}
