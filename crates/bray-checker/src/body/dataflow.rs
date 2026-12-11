use std::collections::BTreeSet;

use bray_ir::{MirBlockId, MirOperationId, MirOperationKind, MirSuccessor, MirTerminatorKind, MirUnit};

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
    fn apply_operation(&self, state: &mut Self::State, operation: &MirOperationKind);

    /// Applies what a terminator does before it selects a successor.
    fn apply_terminator(&self, state: &mut Self::State, terminator: &MirTerminatorKind);

    /// Applies what happens only on the edge to one successor.
    fn apply_edge(&self, state: &mut Self::State, successor: &MirSuccessor<'_>);

    /// Joins an incoming state and returns whether `state` changed.
    fn join(&self, state: &mut Self::State, incoming: &Self::State) -> bool;
}

/// A point of a body: before one of its operations, or before a block's terminator.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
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

        let block_data = unit
            .block(block)
            .unwrap_or_else(|| panic!("replayed {block:?} belongs to its body"));

        for operation in block_data.operations() {
            visit(BodyLocation::Operation(*operation), &state);

            analysis.apply_operation(&mut state, operation_kind(unit, *operation));
        }

        visit(BodyLocation::Terminator(block), &state);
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

        let block_data = unit
            .block(block)
            .unwrap_or_else(|| panic!("ordered {block:?} belongs to its body"));

        let mut state = entries[block_index(block)].clone();

        for operation in block_data.operations() {
            analysis.apply_operation(&mut state, operation_kind(unit, *operation));
        }

        let terminator = block_data.terminator().kind();

        analysis.apply_terminator(&mut state, terminator);

        terminator.for_each_successor_edge(|successor| {
            let mut incoming = state.clone();

            analysis.apply_edge(&mut incoming, &successor);

            if analysis.join(&mut entries[block_index(successor.target())], &incoming) {
                pending.insert(
                    facts
                        .position(successor.target())
                        .expect("a successor of a reachable block is reachable"),
                );
            }
        });
    }

    ForwardResults { entries }
}

fn operation_kind(unit: &MirUnit, operation: MirOperationId) -> &MirOperationKind {
    unit.operation(operation)
        .unwrap_or_else(|| panic!("MIR block lists missing operation {operation:?}"))
        .kind()
}
