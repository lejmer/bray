use std::collections::HashMap;
use std::sync::Arc;

use bray_ir::{
    MirCleanupPhase, MirCleanupPlan, MirEndAction, MirExitCleanup, MirOperationId, MirOperationKind, MirPlace,
    MirProjection, MirProjectionKind, MirUnit, MirValueEnd,
};
use bray_symbols::{CallableExecutionContract, SemanticValueStoreError, TypeId, UnionVariantSymbolId};

use super::cleanup::{PathCleanup, ValueEnd, cleanup_order};
use super::dataflow::{BodyLocation, solve_forward};
use super::facts::{BodyFacts, MovePathId};
use super::initialization::InitializationAnalysis;
use super::loans::{LoanAnalysis, Loans};
use super::obligations::Obligations;

/// What cleanup elaboration needs to know about the types whose values end.
pub struct CleanupTypes<'body> {
    /// The declared execution contract of a type's finalizer, and the success variant of its `Result` when it returns
    /// one. `None` means the type has no finalizer.
    pub finalizer: &'body dyn Fn(TypeId) -> Option<(Arc<CallableExecutionContract>, Option<UnionVariantSymbolId>)>,
    /// The parts of a value of a type that end by themselves when the value ends by its parts. A type whose parts need
    /// no cleanup lists none.
    pub parts: &'body dyn Fn(TypeId) -> Vec<MirProjection>,
    /// Whether a value of a type can contain a borrow. Owners of other types never wait for each other.
    pub carries_borrows: &'body dyn Fn(TypeId) -> bool,
}

/// Decides the cleanup of every scope exit of a checked body.
///
/// Lowering places a cleanup candidate, a task cancellation or lifecycle resolution, for every owner whose scope ends at
/// an exit and for the value an assignment replaces. Consecutive candidates of one phase in a block belong to one exit.
/// The plan says from the body check's results which values may end there, in which order, behind which drop flag, and
/// whether a value's finalizer step is already complete. A value that holds nothing on any path has no end, so
/// elaboration only removes its candidate. A value behind a dereference, an index or a slice always holds one.
pub fn cleanup_plan(
    unit: &MirUnit,
    facts: &BodyFacts,
    obligations: &Obligations<'_>,
    types: &CleanupTypes<'_>,
) -> Result<MirCleanupPlan, SemanticValueStoreError> {
    let initialization = InitializationAnalysis::new(unit, facts);
    let initialized = solve_forward(unit, facts, &initialization);
    let loans = Loans::new(unit, types.carries_borrows);
    let loan_analysis = LoanAnalysis::new(unit, &loans);
    let held = solve_forward(unit, facts, &loan_analysis);

    let mut ends = ValueEnds {
        facts,
        obligations,
        types,
        flags: HashMap::new(),
        flag_places: Vec::new(),
    };

    let mut exits = Vec::new();

    for block in facts.order() {
        for (phase, run) in candidate_runs(unit, *block) {
            let first = run[0].0;
            let at = BodyLocation::Operation(first);
            let mut decided = Vec::new();
            let mut order = Vec::new();

            initialized.replay(&initialization, unit, *block, |location, state| {
                if location == at {
                    let paths = facts.move_paths();

                    decided = run
                        .iter()
                        .map(|(_, place)| {
                            paths
                                .exact(place.storage(), place.projections())
                                .map(|path| (path, PathCleanup::decide(paths, state, path)))
                        })
                        .collect();
                }
            });

            held.replay(&loan_analysis, unit, *block, |location, state| {
                if location == at {
                    let mut owners = run.iter().map(|(_, owner)| owner.storage()).collect::<Vec<_>>();

                    owners.sort();
                    order = cleanup_order(&loans, state, &owners);
                }
            });

            let mut exit = Vec::new();

            for owner in order {
                let index = run
                    .iter()
                    .position(|(_, candidate)| candidate.storage() == owner)
                    .expect("the order lists the exit's owners");

                let place = &run[index].1;

                match &decided[index] {
                    Some((path, cleanup)) => ends.resolve(at, phase, place, *path, cleanup, &mut exit)?,
                    None => ends.push(at, phase, place, None, &mut exit)?,
                }
            }

            exits.push(MirExitCleanup::new(run.iter().map(|(candidate, _)| *candidate), exit));
        }
    }

    Ok(MirCleanupPlan::new(exits, ends.flag_places))
}

/// Turns the cleanup of move paths into the ends of places.
struct ValueEnds<'plan> {
    facts: &'plan BodyFacts,
    obligations: &'plan Obligations<'plan>,
    types: &'plan CleanupTypes<'plan>,
    flags: HashMap<MovePathId, usize>,
    flag_places: Vec<MirPlace>,
}

impl ValueEnds<'_> {
    /// Adds the ends of the value in `place`, whose move path is `path`, in the order they run.
    fn resolve(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        path: MovePathId,
        cleanup: &PathCleanup,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        match cleanup {
            PathCleanup::Whole(end) => self.whole(at, phase, place, (path, place), *end, ends),
            PathCleanup::Parts { rest, parts } => {
                let paths = self.facts.move_paths();

                if paths.child(path, &MirProjectionKind::OwnedTarget).is_some() {
                    self.owned_target_moved(phase, place, path, *rest, parts, ends);

                    return Ok(());
                }

                let projections = (self.types.parts)(place.ty());

                for (named, _) in parts {
                    assert!(
                        projections
                            .iter()
                            .any(|projection| paths.child(path, projection.kind()) == Some(*named)),
                        "{place:?} ends by its parts, but its type lists no part for {named:?}"
                    );
                }

                for projection in projections {
                    let part = MirPlace::new(
                        place.storage(),
                        place.projections().iter().cloned().chain([projection.clone()]),
                        projection.result_type(),
                    );

                    let named = paths
                        .child(path, projection.kind())
                        .and_then(|child| parts.iter().find(|(named, _)| *named == child));

                    match named {
                        Some((child, cleanup)) => self.resolve(at, phase, &part, *child, cleanup, ends)?,
                        None => self.whole(at, phase, &part, (path, place), *rest, ends)?,
                    }
                }

                Ok(())
            }
        }
    }

    /// Adds the end of an owned indirection whose target the body moves out. Its storage policy value ends by a release
    /// alone, by its own state when the body names it and otherwise with the rest of the value. Task cancellation has
    /// nothing left to reach.
    fn owned_target_moved(
        &mut self,
        phase: MirCleanupPhase,
        place: &MirPlace,
        path: MovePathId,
        rest: ValueEnd,
        parts: &[(MovePathId, PathCleanup)],
        ends: &mut Vec<MirValueEnd>,
    ) {
        let paths = self.facts.move_paths();
        let target = paths.child(path, &MirProjectionKind::OwnedTarget);
        let storage = paths.child(path, &MirProjectionKind::OwnedStorage);

        let mut released = rest;

        for (named, cleanup) in parts {
            match cleanup {
                PathCleanup::Whole(ValueEnd::Never) if Some(*named) == target => {}
                PathCleanup::Whole(end) if Some(*named) == storage => released = *end,
                _ => panic!(
                    "{place:?} ends with its owned target partly moved ({parts:?}), which needs the target's own cleanup"
                ),
            }
        }

        if phase == MirCleanupPhase::TaskCancellation {
            return;
        }

        if let Some(flag) = self.flag((path, place), released) {
            ends.push(MirValueEnd::new(place.clone(), flag, MirEndAction::ReleaseStorage));
        }
    }

    /// Adds the end of a value that ends whole. `flagged` is the path and place whose drop flag decides a flagged end:
    /// the value's own, or for a part that ends with the rest of its value, the value's.
    fn whole(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        flagged: (MovePathId, &MirPlace),
        end: ValueEnd,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        match self.flag(flagged, end) {
            Some(flag) => self.push(at, phase, place, flag, ends),
            None => Ok(()),
        }
    }

    /// Returns the drop flag that decides an end, `Some(None)` for an end that always runs, or `None` when the value
    /// never ends here.
    fn flag(&mut self, (path, owner): (MovePathId, &MirPlace), end: ValueEnd) -> Option<Option<usize>> {
        match end {
            ValueEnd::Never => None,
            ValueEnd::Always => Some(None),
            ValueEnd::Flagged => {
                let count = self.flags.len();
                let flag = *self.flags.entry(path).or_insert(count);

                if flag == count {
                    self.flag_places.push(owner.clone());
                }

                Some(Some(flag))
            }
        }
    }

    fn push(
        &mut self,
        at: BodyLocation,
        phase: MirCleanupPhase,
        place: &MirPlace,
        flag: Option<usize>,
        ends: &mut Vec<MirValueEnd>,
    ) -> Result<(), SemanticValueStoreError> {
        // Only a lifecycle resolution runs the finalizer step. Task cancellation reaches into the value either way.
        let complete = match (phase, (self.types.finalizer)(place.ty())) {
            (MirCleanupPhase::LifecycleResolution, Some((contract, success))) => {
                self.obligations.finalizer_completes(at, place, &contract, success)?
            }
            _ => false,
        };

        let action = if complete {
            MirEndAction::Destroy
        } else {
            MirEndAction::Cleanup
        };

        ends.push(MirValueEnd::new(place.clone(), flag, action));

        Ok(())
    }
}

/// Returns the runs of consecutive cleanup candidates of one phase in a block, each with the place of the owner it
/// reaches.
fn candidate_runs(
    unit: &MirUnit,
    block: bray_ir::MirBlockId,
) -> Vec<(MirCleanupPhase, Vec<(MirOperationId, MirPlace)>)> {
    let mut runs = Vec::new();
    let mut run = Vec::new();

    let block = unit.block(block).unwrap_or_else(|| panic!("{block:?} belongs to its body"));

    for operation in block.operations() {
        let data = unit
            .operation(*operation)
            .unwrap_or_else(|| panic!("{operation:?} belongs to its body"));

        let candidate = match data.kind() {
            MirOperationKind::Cleanup { phase, place, .. } if unit.is_cleanup_candidate(*operation) => {
                Some((*phase, place))
            }
            _ => None,
        };

        if let Some((phase, _)) = run.first()
            && candidate.is_none_or(|(next, _)| next != *phase)
        {
            runs.push((
                *phase,
                std::mem::take(&mut run).into_iter().map(|(_, candidate)| candidate).collect(),
            ));
        }

        if let Some((phase, place)) = candidate {
            run.push((phase, (*operation, place.clone())));
        }
    }

    if let Some((phase, _)) = run.first() {
        runs.push((*phase, run.into_iter().map(|(_, candidate)| candidate).collect()));
    }

    runs
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_ir::{
        MirCleanupPhase, MirCleanupPlan, MirEdge, MirEndAction, MirOperand, MirPlace, MirStorageKind, MirUnit,
        MirValueEnd,
    };
    use bray_symbols::{
        BorrowKind, CallableExecutionContract, CallableExecutionDomain, ExecutionProperty, SymbolOrdinal,
    };

    use super::{CleanupTypes, cleanup_plan};
    use crate::body::facts::BodyFacts;
    use crate::body::obligations::Obligations;
    use crate::body::terms::BodyTerms;
    use crate::body::test_support::{Body, RETURN, branch, goto};

    fn plan(body: Body, entry: bray_ir::MirBlockId, types: &CleanupTypes<'_>) -> (MirUnit, MirCleanupPlan) {
        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants);

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, &|_| Arc::new([]));

        let plan = cleanup_plan(&unit, &facts, &obligations, types).expect("test clauses decode");

        (unit, plan)
    }

    const PLAIN: CleanupTypes<'static> = CleanupTypes {
        finalizer: &|_| None,
        parts: &|_| Vec::new(),
        carries_borrows: &|_| true,
    };

    fn end(place: &MirPlace, flag: Option<usize>) -> MirValueEnd {
        MirValueEnd::new(place.clone(), flag, MirEndAction::Cleanup)
    }

    #[test]
    fn an_exit_ends_its_owners_by_their_borrows_and_skips_owners_without_a_value() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [lender, borrower, maybe, gone, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let [entry, moving, exit] = [body.block(), body.block(), body.block()];

        body.store(entry, &lender, MirOperand::Copy(parameter.clone()));

        let loan = body.borrow(entry, BorrowKind::Shared, &lender);

        body.store(entry, &borrower, MirOperand::Value(loan));
        body.store(entry, &maybe, MirOperand::Copy(parameter.clone()));
        body.store(entry, &gone, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Move(gone.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(exit, [])));
        body.store(moving, &sink, MirOperand::Move(maybe.clone()));
        body.end(moving, goto(exit));

        for owner in [&lender, &borrower, &maybe, &gone] {
            body.cleanup(exit, owner);
        }

        body.end(exit, RETURN);

        let (unit, plan) = plan(body, entry, &PLAIN);

        let candidates = unit.block(exit).expect("the exit block exists").operations();

        assert_eq!(plan.exits().len(), 1);
        assert_eq!(plan.exits()[0].candidates(), candidates);

        assert_eq!(
            plan.exits()[0].ends(),
            [
                end(&maybe, Some(0)),
                end(&borrower, None),
                end(&lender, None)
            ]
        );

        assert_eq!(plan.flags(), [maybe]);
    }

    #[test]
    fn a_value_with_a_moved_part_ends_by_its_other_parts() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let (moved, kept) = (body.part(&owner, 0), body.part(&owner, 1));

        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.cleanup(entry, &owner);
        body.end(entry, RETURN);

        let parts = [moved.clone(), kept.clone()].map(|part| part.projections()[0].clone());

        let types = CleanupTypes {
            finalizer: &|_| None,
            parts: &|_| parts.to_vec(),
            carries_borrows: &|_| true,
        };

        let (_, plan) = plan(body, entry, &types);

        assert_eq!(plan.exits()[0].ends(), [end(&kept, None)]);
    }

    #[test]
    fn an_owned_indirection_whose_target_moves_out_releases_only_its_storage() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));
        let pointer = body.owned_target_pointer(&owner);
        let sink = body.storage(MirStorageKind::Temporary);

        let entry = body.block();
        let behind = body.deref(&pointer);

        body.store(entry, &sink, MirOperand::Move(behind));
        body.cleanup_in(entry, MirCleanupPhase::TaskCancellation, &owner);
        body.end(entry, RETURN);

        let (_, cancelled) = plan(body, entry, &PLAIN);

        assert!(cancelled.exits()[0].ends().is_empty());

        let mut resolution = Body::new();
        let owner = resolution.storage(MirStorageKind::Parameter(0));
        let pointer = resolution.owned_target_pointer(&owner);
        let sink = resolution.storage(MirStorageKind::Temporary);

        let entry = resolution.block();
        let behind = resolution.deref(&pointer);

        resolution.store(entry, &sink, MirOperand::Move(behind));
        resolution.cleanup(entry, &owner);
        resolution.end(entry, RETURN);

        let (_, resolved) = plan(resolution, entry, &PLAIN);

        assert_eq!(
            resolved.exits()[0].ends(),
            [MirValueEnd::new(owner, None, MirEndAction::ReleaseStorage)]
        );
    }

    #[test]
    fn a_replaced_value_ends_by_its_own_initialization_and_always_ends_behind_a_reference() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [owner, target, reference, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let (maybe_moved, kept) = (body.part(&owner, 0), body.part(&owner, 1));

        let behind = body.deref(&reference);

        let [entry, moving, first, second, third] = [
            body.block(),
            body.block(),
            body.block(),
            body.block(),
            body.block(),
        ];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &target, MirOperand::Copy(parameter.clone()));

        let loan = body.borrow(entry, BorrowKind::Mutable, &target);

        body.store(entry, &reference, MirOperand::Value(loan));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(first, [])));
        body.store(moving, &sink, MirOperand::Move(maybe_moved.clone()));
        body.end(moving, goto(first));

        // Each replacement ends the old value and writes the new one in the next block.
        for (block, next, place) in [
            (first, second, &maybe_moved),
            (second, third, &kept),
            (third, third, &behind),
        ] {
            body.cleanup(block, place);

            if block == next {
                body.end(block, RETURN);
            } else {
                body.end(block, goto(next));
                body.store(next, place, MirOperand::Copy(parameter.clone()));
            }
        }

        let (_, plan) = plan(body, entry, &PLAIN);

        let ends = plan.exits().iter().map(|exit| exit.ends().to_vec()).collect::<Vec<_>>();

        assert_eq!(
            ends,
            [
                vec![end(&maybe_moved, Some(0))],
                vec![end(&kept, None)],
                vec![end(&behind, None)]
            ]
        );

        assert_eq!(plan.flags(), [maybe_moved]);
    }

    #[test]
    fn a_finalizer_whose_step_has_nothing_to_do_is_complete_only_where_lifecycle_resolution_runs_it() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
        body.cleanup_in(entry, MirCleanupPhase::TaskCancellation, &owner);
        body.cleanup(entry, &owner);
        body.end(entry, RETURN);

        let contract = Arc::new(CallableExecutionContract {
            domains: Arc::new([CallableExecutionDomain {
                ordinal: SymbolOrdinal::new(0),
                entry: Arc::new([]),
                properties: Arc::new([ExecutionProperty::Pure, ExecutionProperty::Total]),
                postconditions: Arc::new([]),
            }]),
            evidence: Arc::new([]),
        });

        let types = CleanupTypes {
            finalizer: &|_| Some((Arc::clone(&contract), None)),
            parts: &|_| Vec::new(),
            carries_borrows: &|_| true,
        };

        let (_, plan) = plan(body, entry, &types);

        let [cancellation, resolution] = plan.exits() else {
            panic!("each phase is its own exit, found {:?}", plan.exits());
        };

        assert_eq!(cancellation.ends()[0].action(), MirEndAction::Cleanup);
        assert_eq!(resolution.ends()[0].action(), MirEndAction::Destroy);
    }
}
