use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{
    AnalysisOperationId, AnyBoundNodeId, BoundExecutionSite, BoundExpressionId, StorageCleanupRemainder,
    StorageExitPoint,
};
use bray_symbols::DependencyFailureKind;

use super::model::{AnalysisEdge, AnalysisRefinement};

/// Distinguishes a reached fault from a continuation admitted to perform its suffix.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::analysis) enum CleanupProgress {
    Fault(DependencyFailureKind, StorageCleanupRemainder),
    Resolving {
        kind: DependencyFailureKind,
        resume: Option<Arc<CleanupResume>>,
    },
    Replacement {
        kind: DependencyFailureKind,
        expression: BoundExpressionId,
        remaining: Option<StorageCleanupRemainder>,
    },
    /// Resumes later in the same operation, after the states that reach its cursor have joined.
    Deferred {
        remaining: StorageCleanupRemainder,
        entered: Option<Arc<Self>>,
    },
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::analysis) struct CleanupResume {
    remainder: StorageCleanupRemainder,
    outer: Option<Arc<Self>>,
}

impl CleanupProgress {
    pub(in crate::analysis) fn failure(&self) -> DependencyFailureKind {
        match self {
            Self::Fault(kind, _) | Self::Resolving { kind, .. } | Self::Replacement { kind, .. } => *kind,
            Self::Deferred { .. } => unreachable!("deferred cleanup resolves within its cleanup operation"),
        }
    }

    pub(in crate::analysis) fn resume(
        progress: &mut Option<Self>,
        point: Option<StorageExitPoint>,
        operation: AnalysisOperationId,
    ) -> Option<StorageCleanupRemainder> {
        if matches!(progress, Some(Self::Deferred { remaining, .. }) if remaining.point == point && remaining.after.operation == operation)
        {
            let Some(Self::Deferred { remaining, entered }) = progress.take() else {
                unreachable!()
            };

            *progress = entered.map(Arc::unwrap_or_clone);

            return Some(remaining);
        }

        progress.as_mut()?.take_remainder(point, operation)
    }

    fn take_remainder(
        &mut self,
        point: Option<StorageExitPoint>,
        operation: AnalysisOperationId,
    ) -> Option<StorageCleanupRemainder> {
        if let Self::Replacement { remaining, .. } = self {
            return remaining
                .as_ref()
                .is_some_and(|remainder| remainder.after.operation == operation)
                .then(|| remaining.take())
                .flatten();
        }

        let Self::Resolving { resume, .. } = self else {
            return None;
        };

        let head = resume
            .as_ref()
            .filter(|head| point.is_some() && head.remainder.point == point)?;

        let result = head.remainder.clone();

        *resume = head.outer.clone();

        Some(result)
    }

    fn remainder(&self) -> Option<&StorageCleanupRemainder> {
        match self {
            Self::Resolving { resume: Some(head), .. } => Some(&head.remainder),
            Self::Replacement { remaining, .. } => remaining.as_ref(),
            Self::Deferred { remaining, .. } => Some(remaining),
            _ => None,
        }
    }

    pub(in crate::analysis) fn defer(active: Option<&Self>, remaining: StorageCleanupRemainder) -> Self {
        Self::Deferred { remaining, entered: active.cloned().map(Arc::new) }
    }

    pub(in crate::analysis) fn during(
        active: Option<&Self>,
        failure: DependencyFailureKind,
        remainder: StorageCleanupRemainder,
    ) -> Self {
        if remainder.point.is_none() {
            let expression = remainder
                .after
                .occurrence
                .expression()
                .expect("replacement cleanup retains its assignment");

            let kind = match active {
                None => failure,
                Some(Self::Replacement { kind, expression: current, .. }) if *current == expression => {
                    primary_failure(*kind, failure)
                }
                _ => unreachable!("replacement resumes its own cleanup before leaving the assignment"),
            };

            return Self::Replacement { kind, expression, remaining: Some(remainder) };
        }

        match active {
            Some(Self::Resolving { kind, resume }) => Self::Resolving {
                kind: primary_failure(*kind, failure),
                resume: Some(Arc::new(CleanupResume { remainder, outer: resume.clone() })),
            },
            None => Self::Fault(failure, remainder),
            Some(Self::Fault(..)) => unreachable!("a fault must enter cleanup before running its continuation"),
            Some(Self::Replacement { .. }) => unreachable!("replacement installs the new value before lexical cleanup"),
            Some(Self::Deferred { .. }) => {
                unreachable!("cleanup consumes its deferred cursor before running its actions")
            }
        }
    }
}

fn primary_failure(previous: DependencyFailureKind, failure: DependencyFailureKind) -> DependencyFailureKind {
    match (previous, failure) {
        (DependencyFailureKind::Panic, _) | (_, DependencyFailureKind::Panic) => DependencyFailureKind::Panic,
        _ => DependencyFailureKind::Cancellation,
    }
}

pub(in crate::analysis) fn cleanup_successor(
    progress: Option<&CleanupProgress>,
    edge: &AnalysisEdge,
) -> Option<Option<CleanupProgress>> {
    match (edge.refinement(), progress) {
        (
            Some(AnalysisRefinement::CleanupOutcome { scope, exit, failure: Some(expected) }),
            Some(CleanupProgress::Fault(actual, remainder)),
        ) if expected == *actual && remainder.point == Some(StorageExitPoint::new(scope, exit)) => {
            Some(Some(CleanupProgress::Resolving {
                kind: expected,
                resume: Some(Arc::new(CleanupResume { remainder: remainder.clone(), outer: None })),
            }))
        }
        (Some(AnalysisRefinement::CleanupOutcome { failure: Some(_), .. }), _)
        | (_, Some(CleanupProgress::Fault(..))) => None,
        (
            Some(AnalysisRefinement::InvocationFailure(
                BoundExecutionSite::Cleanup(AnyBoundNodeId::Expression(site)),
                expected,
            )),
            Some(CleanupProgress::Replacement { kind, expression, remaining: None }),
        ) if expected == *kind && site == *expression => Some(None),
        (Some(AnalysisRefinement::InvocationFailure(BoundExecutionSite::Cleanup(_), _)), _)
        | (_, Some(CleanupProgress::Replacement { .. })) => None,
        (_, Some(CleanupProgress::Deferred { .. })) => {
            unreachable!("deferred cleanup stays within its cleanup operation")
        }
        (Some(AnalysisRefinement::BeginCleanup(kind)), None) => {
            Some(Some(CleanupProgress::Resolving { kind, resume: None }))
        }
        (
            Some(AnalysisRefinement::InvocationFailure(BoundExecutionSite::ScopedExit(_), kind)),
            Some(CleanupProgress::Resolving { kind: active, resume }),
        ) => Some(Some(CleanupProgress::Resolving {
            kind: primary_failure(*active, kind),
            resume: resume.clone(),
        })),
        (
            Some(AnalysisRefinement::InvocationEntry {
                invocation: BoundExecutionSite::ScopedExit(_),
                admitted: false,
            }),
            Some(CleanupProgress::Resolving { resume, .. }),
        ) => Some(Some(CleanupProgress::Resolving {
            kind: DependencyFailureKind::Panic,
            resume: resume.clone(),
        })),
        (Some(AnalysisRefinement::CaughtResult { .. }), _) => Some(None),
        _ => Some(progress.cloned()),
    }
}

pub(super) trait OutcomeState: Clone {
    fn cleanup_progress(&self) -> Option<&CleanupProgress>;
}

/// Runs the cleanup suffixes captured while one operation was applied.
///
/// Suffixes at the same cursor join before they run. Each fault in an expanded array resumes the later
/// elements, and each run defers after one element. Joining at every element keeps the work linear in the
/// number of elements. Earlier positions run first, so they can contribute to later suffixes.
pub(super) fn continue_cleanup<S: OutcomeState + Eq>(
    operation: AnalysisOperationId,
    mut incoming: Vec<S>,
    mut apply: impl FnMut(&mut S, &mut Vec<S>) -> bool,
    mut merge: impl FnMut(&mut S, &S) -> bool,
    mut reached: impl FnMut(S),
) {
    use std::collections::btree_map::Entry;

    let mut waiting = BTreeMap::new();
    let mut iterations = BTreeMap::new();
    let mut captured = Vec::new();

    loop {
        for state in incoming.drain(..) {
            let cursor = state
                .cleanup_progress()
                .and_then(|progress| progress.remainder().map(|remainder| (progress, remainder)));

            let Some((progress, remainder)) = cursor.filter(|(_, remainder)| remainder.after.operation == operation)
            else {
                reached(state);
                continue;
            };

            let position = (
                std::cmp::Reverse(remainder.accesses.len()),
                remainder.after.part,
                remainder.after.kind,
            );

            match waiting.entry((position, progress.clone())) {
                Entry::Vacant(entry) => {
                    entry.insert(state);
                }
                Entry::Occupied(mut entry) if entry.get() != &state => {
                    merge(entry.get_mut(), &state);
                }
                Entry::Occupied(_) => {}
            }
        }

        let Some((_, mut state)) = waiting.pop_first() else {
            break;
        };

        if reach_cleanup_iteration(&mut iterations, &mut state, &mut merge) && apply(&mut state, &mut captured) {
            reached(state);
        }

        incoming.append(&mut captured);
    }
}

fn reach_cleanup_iteration<S: OutcomeState>(
    iterations: &mut BTreeMap<CleanupProgress, S>,
    state: &mut S,
    merge: impl FnOnce(&mut S, &S) -> bool,
) -> bool {
    use std::collections::btree_map::Entry;

    let Some(progress @ CleanupProgress::Deferred { .. }) = state.cleanup_progress() else {
        return true;
    };

    match iterations.entry(progress.clone()) {
        Entry::Vacant(entry) => {
            entry.insert(state.clone());
        }
        Entry::Occupied(mut entry) => {
            if !merge(entry.get_mut(), state) {
                return false;
            }

            state.clone_from(entry.get());
        }
    }

    true
}

/// One reached state for ordinary flow and one for each saved cleanup position.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct CleanupStates<State> {
    ordinary: Option<State>,
    // Widening can combine facts at one saved position. It cannot combine positions.
    cleanup: BTreeMap<CleanupProgress, State>,
}

impl<State> Default for CleanupStates<State> {
    fn default() -> Self {
        Self { ordinary: None, cleanup: BTreeMap::new() }
    }
}

impl<State: OutcomeState> CleanupStates<State> {
    pub(super) fn entry(state: State) -> Self {
        Self { ordinary: Some(state), cleanup: BTreeMap::new() }
    }

    pub(super) fn states(&self) -> impl Iterator<Item = &State> {
        self.ordinary.iter().chain(self.cleanup.values())
    }

    pub(super) fn into_states(self) -> impl Iterator<Item = State> {
        self.ordinary.into_iter().chain(self.cleanup.into_values())
    }

    pub(super) fn take(&mut self) -> impl Iterator<Item = State> + use<State> {
        std::mem::take(self).into_states()
    }

    pub(super) fn joined(&self, mut join: impl FnMut(&mut State, &State)) -> Option<Cow<'_, State>> {
        let mut states = self.states();
        let first = states.next()?;

        let Some(second) = states.next() else {
            return Some(Cow::Borrowed(first));
        };

        // The joined view cannot mutate the states retained by the solver.
        let mut joined = first.clone();

        join(&mut joined, second);

        for state in states {
            join(&mut joined, state);
        }

        Some(Cow::Owned(joined))
    }

    pub(super) fn merge(&mut self, incoming: Cow<'_, State>, join: impl FnOnce(&mut State, &State) -> bool) -> bool {
        let current = match incoming.cleanup_progress() {
            Some(progress) => self.cleanup.get_mut(progress),
            None => self.ordinary.as_mut(),
        };

        if let Some(current) = current {
            return join(current, &incoming);
        }

        match incoming.cleanup_progress().cloned() {
            Some(progress) => {
                self.cleanup.insert(progress, incoming.into_owned());
            }
            None => self.ordinary = Some(incoming.into_owned()),
        }

        true
    }
}
