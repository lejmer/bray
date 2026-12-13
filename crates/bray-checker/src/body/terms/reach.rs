use std::collections::{BTreeSet, HashMap};

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{
    MirCallTarget, MirCleanupPhase, MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirStorageKind,
    MirTerminatorKind, MirUnit,
};

use crate::body::dataflow::BodyLocation;
use crate::body::dense::{DenseIndex, DenseSet};
use crate::body::facts::BodyFacts;
use crate::body::loans::{BodyLoans, LoanAnalysis, LoanId, LoanState, is_behind_reference};

/// What the locations of a body can change besides the places that they name.
///
/// Code can write to storage of the body only through a mutable borrow that it gets, through a raw pointer, or because
/// the storage is static. What a shared borrow reaches stays as it is while the borrow is in use.
pub(super) struct Reach {
    /// The storages that any other code may change, because they are static or the body makes a raw pointer to them.
    pub(super) exposed: Box<[MirStorageId]>,
    /// The loans that each location may write through.
    written: HashMap<BodyLocation, Box<[LoanId]>>,
}

impl Reach {
    pub(super) fn new(unit: &MirUnit, facts: &BodyFacts, body: &BodyLoans<'_>) -> Self {
        let BodyLoans { loans, held } = body;
        let analysis = LoanAnalysis::new(unit, facts, loans);

        let mut exposed = unit
            .storages_with_ids()
            .filter(|(_, storage)| {
                matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
            })
            .map(|(storage, _)| storage)
            .collect::<BTreeSet<_>>();

        let mut written = HashMap::new();

        for block in facts.order() {
            held.replay(&analysis, unit, *block, |location, state| {
                let mut reached = DenseSet::empty(loans.len());

                match location {
                    BodyLocation::Operation(id) => {
                        let operation = unit.operation(id).expect("a block lists operations of its body").kind();
                        let others = runs_other_code(operation);

                        if others || matches!(operation, MirOperationKind::Memory(_)) {
                            analysis.add_operation_loans(state, operation, &mut reached);
                        }

                        if matches!(operation, MirOperationKind::Memory(_)) {
                            exposed.extend(
                                reached
                                    .iter()
                                    .map(|loan| loans.loan(loan))
                                    .filter(|loan| loan.is_made_by_body())
                                    .map(|loan| loan.place().storage()),
                            );
                        }

                        if !others {
                            reached.clear();
                        }

                        operation.for_each_place_effect(|storage, projections, effect| {
                            add_written(facts, body, state, (storage, projections, effect), others, &mut reached);
                        });
                    }
                    BodyLocation::Terminator(block) => {
                        let terminator = unit.block(block).expect("an ordered block belongs to its body").terminator();

                        // Other tasks run meanwhile, and they may hold any borrow that the body made.
                        if stops_the_body(terminator.kind()) {
                            for index in 0..loans.len() {
                                reached.insert(LoanId::from_index(index));
                            }
                        }

                        let mut add = |storage, projections: &[_], effect| {
                            add_written(facts, body, state, (storage, projections, effect), false, &mut reached);
                        };

                        terminator.kind().for_each_place_effect(&mut add);

                        terminator
                            .kind()
                            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut add));
                    }
                }

                let loans = state.writable(loans, &reached);

                if !loans.is_empty() {
                    written.insert(location, loans);
                }
            });
        }

        Self { exposed: exposed.into_iter().collect(), written }
    }

    /// Returns the loans that a location may write through.
    pub(super) fn written(&self, location: BodyLocation) -> &[LoanId] {
        self.written.get(&location).map_or(&[], |loans| loans)
    }
}

/// Adds the loans through which a change of a place writes: those of the reference on the way to it, and when other
/// code makes the change, those of the changed value too.
fn add_written(
    facts: &BodyFacts,
    body: &BodyLoans<'_>,
    state: &LoanState,
    (storage, projections, effect): (MirStorageId, &[MirProjection], MirPlaceEffect),
    by_other_code: bool,
    into: &mut DenseSet<LoanId>,
) {
    if changes(effect) && (by_other_code || is_behind_reference(projections)) {
        let (storage, _) = facts.move_paths().named(storage, projections);

        state.add_storage_loans(&body.loans, storage, into);
    }
}

/// Whether an effect leaves another value in its place, or none.
pub(super) const fn changes(effect: MirPlaceEffect) -> bool {
    !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(_))
}

/// Whether an operation runs code that may write to places of the body, or writes through a raw pointer itself.
pub(super) fn runs_other_code(operation: &MirOperationKind) -> bool {
    match operation {
        // A predicate only observes.
        MirOperationKind::Call(call) => !matches!(call.target(), MirCallTarget::Predicate(_)),
        // A request to cancel doesn't wait for the task, so the task still holds what it borrows.
        MirOperationKind::Cleanup { phase, .. } => *phase == MirCleanupPhase::LifecycleResolution,
        MirOperationKind::Memory(memory) => !matches!(memory.kind(), CheckedMemoryOperationKind::Address { .. }),
        MirOperationKind::Async(_)
        | MirOperationKind::Host(_)
        | MirOperationKind::Quiesce { .. }
        | MirOperationKind::ReleaseBuffer { .. }
        | MirOperationKind::ReleaseOwnedStorage { .. }
        | MirOperationKind::Destroy { .. } => true,
        _ => false,
    }
}

/// Whether other code may run between a terminator and its successors.
pub(super) const fn stops_the_body(terminator: &MirTerminatorKind) -> bool {
    matches!(
        terminator,
        MirTerminatorKind::Suspend { .. } | MirTerminatorKind::InlineAssembly(_)
    )
}
