use std::collections::BTreeSet;
use std::sync::Arc;

use bray_ir::{MirCleanupPhase, MirOperationId, MirOperationKind, MirStorageId, MirUnit};
use bray_symbols::{CallableExecutionContract, SemanticValueStoreError, TypeId, UnionVariantSymbolId};

use super::cleanup::{PathCleanup, ValueEnd, cleanup_order};
use super::dataflow::{BodyLocation, solve_forward};
use super::facts::{BodyFacts, MovePathId};
use super::initialization::InitializationAnalysis;
use super::loans::{LoanAnalysis, Loans};
use super::obligations::Obligations;

/// The declared execution contract of a type's finalizer, and the success variant of its `Result` when it returns one.
/// `None` means the type has no finalizer.
pub type Finalizers<'body> =
    &'body dyn Fn(TypeId) -> Option<(Arc<CallableExecutionContract>, Option<UnionVariantSymbolId>)>;

/// The cleanup of one owner at a scope exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerCleanup {
    /// The cleanup candidate that lowering placed for the owner.
    pub candidate: MirOperationId,
    /// The owner that ends.
    pub owner: MirStorageId,
    /// How the owner's value ends there.
    pub cleanup: PathCleanup,
    /// Whether the owner's finalizer step is already complete there, so cleanup skips it.
    pub complete: bool,
}

/// What cleanup elaboration does at each scope exit of one checked body.
///
/// Lowering places a cleanup candidate for every owner whose scope ends at an exit: a lifecycle resolution of the
/// owner's whole storage. Consecutive candidates in a block belong to one exit. The plan decides from the body check's
/// results how each owner ends there and in which order the owners end. A candidate whose owner holds no value on any
/// path is not in the plan, so elaboration removes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CleanupPlan {
    exits: Box<[Box<[OwnerCleanup]>]>,
    flags: BTreeSet<MovePathId>,
}

impl CleanupPlan {
    /// Decides the cleanup of every scope exit of a checked body.
    pub fn new(
        unit: &MirUnit,
        facts: &BodyFacts,
        obligations: &Obligations<'_>,
        finalizers: Finalizers<'_>,
    ) -> Result<Self, SemanticValueStoreError> {
        let initialization = InitializationAnalysis::new(unit, facts);
        let initialized = solve_forward(unit, facts, &initialization);
        let loans = Loans::new(unit);
        let loan_analysis = LoanAnalysis::new(unit, &loans);
        let held = solve_forward(unit, facts, &loan_analysis);
        let paths = facts.move_paths();
        let mut exits = Vec::new();
        let mut flags = BTreeSet::new();

        for block in facts.order() {
            for run in candidate_runs(unit, *block) {
                let first = BodyLocation::Operation(run[0].0);
                let mut decided = Vec::new();
                let mut order = Vec::new();

                initialized.replay(&initialization, unit, *block, |location, state| {
                    if location == first {
                        decided = run
                            .iter()
                            .map(|(_, owner)| PathCleanup::decide(paths, state, paths.root(*owner)))
                            .collect();
                    }
                });

                held.replay(&loan_analysis, unit, *block, |location, state| {
                    if location == first {
                        let mut owners = run.iter().map(|(_, owner)| *owner).collect::<Vec<_>>();

                        owners.sort();
                        order = cleanup_order(&loans, state, &owners);
                    }
                });

                let mut exit = Vec::with_capacity(run.len());

                for owner in order {
                    let index = run
                        .iter()
                        .position(|(_, candidate)| *candidate == owner)
                        .expect("the order lists the exit's owners");

                    let (candidate, _) = run[index];

                    let cleanup = decided[index].clone();

                    cleanup.for_each_flag(paths.root(owner), |path| {
                        flags.insert(path);
                    });

                    let complete = match (&cleanup, finalizers(paths.ty(paths.root(owner)))) {
                        (PathCleanup::Whole(ValueEnd::Always | ValueEnd::Flagged), Some((contract, success))) => {
                            let place = unit
                                .storage(owner)
                                .map(|storage| bray_ir::MirPlace::new(owner, [], storage.ty()))
                                .unwrap_or_else(|| panic!("{owner:?} belongs to its body"));

                            obligations.finalizer_completes(first, &place, &contract, success)?
                        }
                        _ => false,
                    };

                    if cleanup != PathCleanup::Whole(ValueEnd::Never) {
                        exit.push(OwnerCleanup { candidate, owner, cleanup, complete });
                    }
                }

                exits.push(exit.into_boxed_slice());
            }
        }

        Ok(Self { exits: exits.into_boxed_slice(), flags })
    }

    /// Returns each scope exit's owners that may hold a value there, in the order they end.
    pub fn exits(&self) -> &[Box<[OwnerCleanup]>] {
        &self.exits
    }

    /// Returns the move paths whose cleanup a drop flag decides at run time.
    pub fn flags(&self) -> impl Iterator<Item = MovePathId> + '_ {
        self.flags.iter().copied()
    }
}

/// Returns the runs of consecutive cleanup candidates in a block, each with the owner it ends.
fn candidate_runs(unit: &MirUnit, block: bray_ir::MirBlockId) -> Vec<Vec<(MirOperationId, MirStorageId)>> {
    let mut runs = Vec::new();
    let mut run = Vec::new();

    let block = unit.block(block).unwrap_or_else(|| panic!("{block:?} belongs to its body"));

    for operation in block.operations() {
        let data = unit
            .operation(*operation)
            .unwrap_or_else(|| panic!("{operation:?} belongs to its body"));

        match data.kind() {
            MirOperationKind::Cleanup {
                phase: MirCleanupPhase::LifecycleResolution, place, ..
            } if place.projections().is_empty() => run.push((*operation, place.storage())),
            _ if !run.is_empty() => runs.push(std::mem::take(&mut run)),
            _ => {}
        }
    }

    if !run.is_empty() {
        runs.push(run);
    }

    runs
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_ir::{MirEdge, MirOperand, MirStorageKind};
    use bray_symbols::{
        BorrowKind, CallableExecutionContract, CallableExecutionDomain, ExecutionProperty, SymbolOrdinal,
    };

    use super::{CleanupPlan, Finalizers};
    use crate::body::cleanup::{PathCleanup, ValueEnd};
    use crate::body::facts::BodyFacts;
    use crate::body::obligations::Obligations;
    use crate::body::terms::BodyTerms;
    use crate::body::test_support::{Body, RETURN, branch, goto};
    use crate::execution_guarantees::ValueTypes;

    fn plan(body: Body, entry: bray_ir::MirBlockId, finalizers: Finalizers<'_>) -> (bray_ir::MirUnit, CleanupPlan) {
        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants);

        let obligations = Obligations::new(
            &unit,
            &facts,
            &terms,
            &constants,
            &|_| Arc::new([]),
            Arc::new(ValueTypes::default()),
        );

        let plan = CleanupPlan::new(&unit, &facts, &obligations, finalizers).expect("test clauses decode");

        (unit, plan)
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

        let (unit, plan) = plan(body, entry, &|_| None);

        let paths = BodyFacts::new(&unit);

        let ended = plan.exits()[0]
            .iter()
            .map(|owner| (owner.owner, owner.cleanup.clone(), owner.complete))
            .collect::<Vec<_>>();

        assert_eq!(plan.exits().len(), 1);

        assert_eq!(
            ended,
            [
                (maybe.storage(), PathCleanup::Whole(ValueEnd::Flagged), false),
                (borrower.storage(), PathCleanup::Whole(ValueEnd::Always), false),
                (lender.storage(), PathCleanup::Whole(ValueEnd::Always), false),
            ]
        );

        assert_eq!(plan.flags().collect::<Vec<_>>(), [paths.move_paths().root(maybe.storage())]);
    }

    #[test]
    fn a_finalizer_whose_step_has_nothing_to_do_is_complete() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &owner, MirOperand::Copy(parameter));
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

        let (_, plan) = plan(body, entry, &|_| Some((Arc::clone(&contract), None)));

        assert!(plan.exits()[0][0].complete);
    }
}
