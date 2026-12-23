use std::collections::{BTreeMap, HashMap};

use bray_ir::{
    MirBlockId, MirCleanupState, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirStorageId,
    MirSuccessor, MirTerminatorKind, MirUnit,
};
use bray_symbols::{ConstantValueId, ConstantValueKind, ExecutionProperty, SemanticValueStore};

use super::find::{CheckedOutcome, Fact};
use super::operations::ContractCall;
use super::paths::{not, on_paths, took_path};
use crate::flow::dataflow::{ForwardAnalysis, solve_forward};
use crate::flow::facts::BodyFacts;
use crate::constant::integer_to_usize;

/// The states of a collection that say that one of its calls didn't complete.
const FAILURES: [MirCleanupState; 2] = [MirCleanupState::Cancelled, MirCleanupState::Panicked];

/// Whether a cleanup in a body calls a finalizer or a destructor that promises something.
pub fn cleanups_promise(unit: &MirUnit) -> bool {
    unit.operations()
        .iter()
        .filter_map(ContractCall::of)
        .any(|call| call.is_cleanup() && !call.behaviors.body().predicate_guarantees().is_empty())
}

/// The calls of a body's cleanups that may fail, and the edges that only a cleanup without a failure takes.
///
/// A cleanup goes on after a call that panics, so what such a call promises holds only from one of these edges on.
#[derive(Default)]
pub(in crate::flow) struct CleanupCalls {
    /// The calls, each with the number of the path condition that says that it completed.
    calls: HashMap<MirOperationId, u32>,
    /// The calls that have completed on an edge.
    completed: HashMap<(MirBlockId, MirBlockId), Vec<MirOperationId>>,
}

impl CleanupCalls {
    pub(in crate::flow) fn new(unit: &MirUnit, facts: &BodyFacts, constants: &SemanticValueStore) -> Self {
        let mut calls = HashMap::new();

        for block in facts.order() {
            let data = unit.block(*block).expect("an ordered block belongs to its body");

            for operation in data.operations() {
                let call = ContractCall::of(unit.operation(*operation).expect("an operation belongs to its body"));

                let may_fail = call
                    .is_some_and(|call| call.is_cleanup() && !call.behaviors.body().promises(ExecutionProperty::Total));

                if may_fail && CheckedOutcome::of(data, *operation).is_none() {
                    let number = u32::try_from(calls.len()).expect("the operations of a body fit its identities");

                    calls.insert(*operation, number);
                }
            }
        }

        if calls.is_empty() {
            return Self::default();
        }

        let analysis = CompletionAnalysis { constants, calls: &calls };
        let started = solve_forward(unit, facts, &analysis);
        let mut completed = HashMap::new();

        for block in facts.order() {
            let data = unit.block(*block).expect("an ordered block belongs to its body");

            let MirTerminatorKind::Switch { .. } = data.terminator().kind() else {
                continue;
            };

            let mut state = started.entry(*block).clone();

            for id in data.operations() {
                let operation = unit.operation(*id).expect("an operation belongs to its body");

                analysis.apply_operation(&mut state, *id, operation);
            }

            data.terminator().kind().for_each_successor(|target| {
                if let Some(ended) = analysis.ended_well(data.terminator().kind(), target) {
                    let calls = state
                        .iter()
                        .filter(|(_, report)| **report == Report::Into(ended))
                        .map(|(call, _)| *call)
                        .collect();

                    completed.insert((*block, target), calls);
                }
            });
        }

        Self { calls, completed }
    }

    /// Returns how many path conditions say that a call completed. They are the first ones of the body.
    pub(super) fn count(&self) -> u32 {
        u32::try_from(self.calls.len()).expect("the operations of a body fit its identities")
    }

    /// Whether nothing right after a call tells if it completed.
    pub(super) fn awaits(&self, call: MirOperationId) -> bool {
        self.calls.contains_key(&call)
    }

    /// Returns the calls that have completed once an edge is taken.
    pub(super) fn completed(&self, from: MirBlockId, to: MirBlockId) -> &[MirOperationId] {
        self.completed.get(&(from, to)).map_or(&[], |calls| calls)
    }

    /// Returns that the calls which have completed once an edge is taken did so.
    pub(super) fn completions(&self, from: MirBlockId, to: MirBlockId) -> impl Iterator<Item = Fact> {
        self.completed(from, to)
            .iter()
            .map(|call| (took_path(self.calls[call], [0]), true))
    }

    /// Returns what a call promises as it holds right after the call.
    pub(super) fn promised(&self, call: MirOperationId, (condition, holds): Fact) -> Fact {
        let Some(number) = self.calls.get(&call) else {
            return (condition, holds);
        };

        let condition = if holds {
            condition
        } else {
            not(condition)
        };

        (on_paths(*number, [0], condition), true)
    }
}

/// How the end of a call that has started will be known.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Report {
    /// The operation that names the state of its collection follows.
    Unnamed,
    /// The state in this storage says whether a call of the collection failed.
    Into(MirStorageId),
    /// Nothing says it any more.
    Lost,
}

/// Follows the collections that the calls of a cleanup report into.
///
/// An operation that ends a value names the collection of the calls that the end makes.
struct CompletionAnalysis<'body> {
    constants: &'body SemanticValueStore,
    calls: &'body HashMap<MirOperationId, u32>,
}

impl CompletionAnalysis<'_> {
    /// Returns the storage of the state of a collection, when a terminator goes to `target` only if it has no failure.
    fn ended_well(&self, terminator: &MirTerminatorKind, target: MirBlockId) -> Option<MirStorageId> {
        let MirTerminatorKind::Switch {
            discriminant: MirOperand::Copy(state),
            cases,
            otherwise,
        } = terminator
        else {
            return None;
        };

        let leads_here = |failure: &MirCleanupState| {
            let selected = cases.iter().find(|case| self.is_state(case.value(), *failure));

            selected.map_or(otherwise, |case| case.edge()).target() == target
        };

        whole_storage(state).filter(|_| !FAILURES.iter().any(leads_here))
    }

    /// Whether a collection that gets a new state still says that an earlier call failed.
    fn keeps_failure(&self, state: &MirOperand) -> bool {
        let MirOperand::Constant { value, .. } = state else {
            return false;
        };

        FAILURES.iter().any(|state| self.is_state(*value, *state))
    }

    fn is_state(&self, value: ConstantValueId, state: MirCleanupState) -> bool {
        match self.constants.shared_constant_value_data(value).kind() {
            ConstantValueKind::Integer(value) => {
                integer_to_usize(value).is_some_and(|value| u32::try_from(value) == Ok(state.code()))
            }
            _ => false,
        }
    }
}

impl ForwardAnalysis for CompletionAnalysis<'_> {
    type State = BTreeMap<MirOperationId, Report>;

    fn unreached(&self) -> Self::State {
        BTreeMap::new()
    }

    fn entry(&self) -> Self::State {
        BTreeMap::new()
    }

    fn apply_operation(&self, state: &mut Self::State, id: MirOperationId, operation: &MirOperation) {
        if self.calls.contains_key(&id) {
            state.insert(id, Report::Unnamed);
        }

        if state.is_empty() {
            return;
        }

        if let Some(collection) = operation.kind().cleanup_collection() {
            let named = whole_storage(collection.state()).map_or(Report::Lost, Report::Into);

            for report in state.values_mut().filter(|report| **report == Report::Unnamed) {
                *report = named;
            }
        }

        // A collection that starts again says nothing about the calls from before.
        if let MirOperationKind::Store { destination, value, .. } = operation.kind()
            && !self.keeps_failure(value)
        {
            for report in state
                .values_mut()
                .filter(|report| **report == Report::Into(destination.storage()))
            {
                *report = Report::Lost;
            }
        }
    }

    fn apply_terminator(&self, _: &mut Self::State, _: MirBlockId, _: &MirTerminatorKind) {}

    fn apply_edge(&self, _: &mut Self::State, _: MirBlockId, _: &MirSuccessor<'_>) {}

    fn join(&self, state: &mut Self::State, _: MirBlockId, incoming: &Self::State) -> bool {
        let mut changed = false;

        for (call, incoming) in incoming {
            // A path that didn't run the call says nothing about it, and what the call promises doesn't hold there.
            let report = state.entry(*call).or_insert_with(|| {
                changed = true;

                *incoming
            });

            if *report != *incoming && *report != Report::Lost {
                *report = Report::Lost;
                changed = true;
            }
        }

        changed
    }
}

fn whole_storage(place: &MirPlace) -> Option<MirStorageId> {
    place.projections().is_empty().then(|| place.storage())
}
