use std::collections::HashSet;

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{MirOperand, MirOperationKind, MirPlace, MirStorageId, MirUnit};
use bray_symbols::{PredicateDefinitionSymbolId, TypeId};

use super::derived::derived_values;

use super::dense::DenseSet;
use super::initialization::InitializationState;
use super::loans::{LoanState, Loans};
use super::paths::{MovePathId, MovePaths};

/// The value that a finalizer or a destructor ends. The parts of it that the body moves out end with it, so ending one
/// isn't a successful exit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CleanupReceiver {
    /// The storage of the receiver.
    pub storage: MirStorageId,
    /// The trusted predicate `part_of`, which says of another value that it was a part of the receiver.
    pub part_of: Option<PredicateDefinitionSymbolId>,
    /// The memory field types of the body whose values own the memory that they point to.
    pub memory_owners: HashSet<TypeId>,
}

impl CleanupReceiver {
    /// Returns the receiver's storage and the storages whose every value the body moved out of it, out of memory that
    /// it owns, or out of another such storage.
    pub(super) fn moved_parts(&self, unit: &MirUnit) -> HashSet<MirStorageId> {
        let owns_memory = |place: &MirPlace| {
            place
                .projections()
                .iter()
                .any(|part| self.memory_owners.contains(&part.source_type()))
        };

        // The storages whose values are pointers that the body copied out of memory that the receiver owns.
        let pointers = derived_values(
            unit,
            HashSet::from([self.storage]),
            |place| place.storage() != self.storage || owns_memory(place),
            |_, _| None,
        );

        derived_values(
            unit,
            HashSet::from([self.storage]),
            |_| true,
            |kind, origins| {
                let MirOperationKind::Memory(memory) = kind else {
                    return None;
                };

                let source = |operand: &MirOperand| match operand {
                    MirOperand::Copy(place) | MirOperand::Move(place) => Some(place.storage()),
                    MirOperand::Value(value) => origins.get(value).copied(),
                    _ => None,
                };

                match (memory.kind(), memory.operands().first()?) {
                    (
                        CheckedMemoryOperationKind::Read { .. },
                        MirOperand::Copy(pointer) | MirOperand::Move(pointer),
                    ) if owns_memory(pointer)
                        || (pointer.storage() != self.storage && pointers.contains(&pointer.storage())) =>
                    {
                        Some(self.storage)
                    }
                    (
                        CheckedMemoryOperationKind::RawBufferPop { .. }
                        | CheckedMemoryOperationKind::UninitMove { .. }
                        | CheckedMemoryOperationKind::UninitAssumeInitialized { .. },
                        owner,
                    ) => source(owner),
                    _ => None,
                }
            },
        )
    }
}

/// Whether a place is a destructor's own receiver, which ends by its parts because the destructor is its lifecycle
/// behavior.
pub(super) fn is_destructor_receiver(unit: &MirUnit, place: &MirPlace) -> bool {
    place.projections().is_empty()
        && unit
            .cleanup_continuation()
            .is_some_and(|continuation| continuation.receiver() == place.storage())
}

/// Whether a value ends when its owner's scope ends.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ValueEnd {
    /// The value is gone on every path, so nothing runs.
    Never,
    /// The value is there on every path and ends.
    Always,
    /// The value is there on some paths only. The path's drop flag decides at run time.
    Flagged,
}

/// The cleanup of one move path where its owner's scope ends.
///
/// Cleanup elaboration turns this into MIR. It runs whole-value lifecycle behavior only for `Whole`. The flow checker
/// rejects a value with whole-value lifecycle behavior that may end without a part, so a value that ends by its parts
/// has none, apart from a destructor's own receiver.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathCleanup {
    /// Every part holds a value exactly where the path does, so the value ends as a whole.
    Whole(ValueEnd),
    /// Parts the body names separately end by themselves. The rest of the value follows the path's own state.
    Parts {
        /// The end of the parts the body never names separately.
        rest: ValueEnd,
        /// The parts the body names separately, in the order the body first names them.
        parts: Box<[(MovePathId, PathCleanup)]>,
    },
}

impl PathCleanup {
    /// Decides the cleanup of a path from the initialization state where its scope ends.
    pub fn decide(paths: &MovePaths, state: &InitializationState, path: MovePathId) -> Self {
        let own = state.own_state(path);

        if state.holds_together(paths, path) {
            return Self::Whole(value_end(own, path));
        }

        let parts = paths
            .children(path)
            .iter()
            .map(|part| (*part, Self::decide(paths, state, *part)))
            .collect();

        Self::Parts { rest: value_end(own, path), parts }
    }

    /// Returns the cleanup of a value whose own lifecycle behavior already runs, as that of a destructor's receiver
    /// does. Only its parts are left to end.
    pub fn by_parts(self) -> Self {
        match self {
            Self::Whole(rest) => Self::Parts { rest, parts: Box::default() },
            parts @ Self::Parts { .. } => parts,
        }
    }
}

fn value_end((initialized, uninitialized): (bool, bool), path: MovePathId) -> ValueEnd {
    match (initialized, uninitialized) {
        (true, false) => ValueEnd::Always,
        (false, true) => ValueEnd::Never,
        (true, true) => ValueEnd::Flagged,
        (false, false) => panic!("the cleanup of {path:?} is decided at a point no path reaches"),
    }
}

/// Orders the owners that end at one scope exit.
///
/// An owner that may hold a borrow of another owner, directly or through what it borrows, ends first. Owners without
/// such a dependency end in reverse declaration order. `owners` lists the owners in declaration order. A borrow that came
/// in with an input doesn't count, because it leads to storage of the caller and not to the input's own.
///
/// The loans only say what an owner may hold, so owners passed to one call can seem to depend on each other. When every
/// remaining owner seems to wait for another, the last declared of them ends first, as it would without dependencies.
/// The flow checker rejects owners that may hold borrows of each other where the end of either may run code, so the
/// ends of owners in such a circle do nothing.
pub fn cleanup_order(loans: &Loans<'_>, state: &LoanState, owners: &[MirStorageId]) -> Vec<MirStorageId> {
    let depends_on = dependencies(loans, state, owners);

    let mut ended = vec![false; owners.len()];
    let mut order = Vec::with_capacity(owners.len());

    while order.len() < owners.len() {
        // An owner may end once no pending owner still holds a borrow of it.
        let next = (0..owners.len())
            .rev()
            .find(|candidate| {
                !ended[*candidate] && (0..owners.len()).all(|holder| ended[holder] || !depends_on[holder][*candidate])
            })
            .or_else(|| (0..owners.len()).rev().find(|candidate| !ended[*candidate]))
            .expect("an owner is still pending");

        ended[next] = true;
        order.push(owners[next]);
    }

    order
}

/// Returns the pairs of owners that end at one scope exit and may hold borrows of each other that the body made.
/// `owners` lists the owners in declaration order, and each pair is in that order.
pub fn mutual_borrows(loans: &Loans<'_>, state: &LoanState, owners: &[MirStorageId]) -> Vec<[MirStorageId; 2]> {
    let depends_on = dependencies(loans, state, owners);

    (0..owners.len())
        .flat_map(|first| ((first + 1)..owners.len()).map(move |second| (first, second)))
        .filter(|(first, second)| depends_on[*first][*second] && depends_on[*second][*first])
        .map(|(first, second)| [owners[first], owners[second]])
        .collect()
}

/// Returns for each owner whether it may hold a borrow that the body made of each other owner, directly or through what
/// it borrows.
fn dependencies(loans: &Loans<'_>, state: &LoanState, owners: &[MirStorageId]) -> Vec<Vec<bool>> {
    owners
        .iter()
        .map(|owner| {
            let mut held = DenseSet::empty(loans.len());

            state.add_storage_loans(loans, *owner, &mut held);
            state.close_over_referents(loans, &mut held);

            owners
                .iter()
                .map(|other| {
                    other != owner
                        && held.iter().any(|loan| {
                            let loan = loans.loan(loan);

                            loan.is_made_by_body() && loan.place().storage() == *other
                        })
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirBlockId, MirEdge, MirOperand, MirPlace, MirStorageId, MirStorageKind, MirUnit};
    use bray_symbols::{BorrowKind, SemanticValueStore, TypeId};

    use super::{PathCleanup, ValueEnd, cleanup_order};
    use crate::flow::dataflow::{BodyLocation, solve_forward};
    use crate::flow::facts::BodyFacts;
    use crate::flow::loans::{LoanAnalysis, Loans};
    use crate::flow::paths::MovePathId;
    use crate::flow::test_support::{Body, RETURN, branch, exact_path, goto, initialization_before_terminator, rules};

    fn cleanup(unit: &MirUnit, block: MirBlockId, owner: &MirPlace) -> PathCleanup {
        initialization_before_terminator(unit, block, |paths, state| {
            PathCleanup::decide(paths, state, exact_path(paths, owner))
        })
    }

    fn path(unit: &MirUnit, block: MirBlockId, place: &MirPlace) -> MovePathId {
        initialization_before_terminator(unit, block, |paths, _| exact_path(paths, place))
    }

    #[test]
    fn a_value_that_is_there_or_gone_on_every_path_ends_whole_without_a_flag() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [kept, moved, sink] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Temporary),
        ];

        let entry = body.block();

        body.store(entry, &kept, MirOperand::Copy(parameter.clone()));
        body.store(entry, &moved, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Move(moved.clone()));
        body.end(entry, RETURN);

        let unit = body.finish(entry);

        assert_eq!(cleanup(&unit, entry, &kept), PathCleanup::Whole(ValueEnd::Always));

        assert_eq!(cleanup(&unit, entry, &moved), PathCleanup::Whole(ValueEnd::Never));
    }

    #[test]
    fn a_value_moved_on_one_path_ends_whole_behind_its_drop_flag() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let part = body.part(&owner, 0);

        let [entry, moving, join] = [body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Copy(part));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(join, [])));
        body.store(moving, &sink, MirOperand::Move(owner.clone()));
        body.end(moving, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);

        assert_eq!(cleanup(&unit, join, &owner), PathCleanup::Whole(ValueEnd::Flagged));
    }

    #[test]
    fn a_value_with_a_moved_part_ends_by_its_remaining_parts() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        let (always_moved, sometimes_moved) = (body.part(&owner, 0), body.part(&owner, 1));

        let [entry, moving, join] = [body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.store(entry, &sink, MirOperand::Move(always_moved.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(moving, []), MirEdge::new(join, [])));
        body.store(moving, &sink, MirOperand::Move(sometimes_moved.clone()));
        body.end(moving, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);

        let (always, sometimes) = (path(&unit, join, &always_moved), path(&unit, join, &sometimes_moved));

        assert_eq!(
            cleanup(&unit, join, &owner),
            PathCleanup::Parts {
                rest: ValueEnd::Always,
                parts: Box::new([
                    (always, PathCleanup::Whole(ValueEnd::Never)),
                    (sometimes, PathCleanup::Whole(ValueEnd::Flagged)),
                ]),
            }
        );
    }

    #[test]
    fn a_value_moved_whole_on_one_path_and_by_a_part_on_another_flags_its_rest() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let part = body.part(&owner, 0);

        let [entry, whole, partly, join] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(whole, []), MirEdge::new(partly, [])));
        body.store(whole, &sink, MirOperand::Move(owner.clone()));
        body.end(whole, goto(join));
        body.store(partly, &sink, MirOperand::Move(part.clone()));
        body.end(partly, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);

        let moved = path(&unit, join, &part);

        assert_eq!(
            cleanup(&unit, join, &owner),
            PathCleanup::Parts {
                rest: ValueEnd::Flagged,
                parts: Box::new([(moved, PathCleanup::Whole(ValueEnd::Never))]),
            }
        );
    }

    #[test]
    fn a_value_moved_whole_kept_or_moved_by_a_part_ends_by_its_parts_where_the_paths_join() {
        // After the join both the owner and its part may be there or gone, but not on the same paths.
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let part = body.part(&owner, 0);

        let [entry, whole, other, partly, join] = [
            body.block(),
            body.block(),
            body.block(),
            body.block(),
            body.block(),
        ];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(whole, []), MirEdge::new(other, [])));
        body.store(whole, &sink, MirOperand::Move(owner.clone()));
        body.end(whole, goto(join));
        body.end(other, branch(&parameter, MirEdge::new(partly, []), MirEdge::new(join, [])));
        body.store(partly, &sink, MirOperand::Move(part.clone()));
        body.end(partly, goto(join));
        body.end(join, RETURN);

        let unit = body.finish(entry);
        let moved = path(&unit, join, &part);

        assert_eq!(
            cleanup(&unit, join, &owner),
            PathCleanup::Parts {
                rest: ValueEnd::Flagged,
                parts: Box::new([(moved, PathCleanup::Whole(ValueEnd::Flagged))]),
            }
        );
    }

    #[test]
    fn a_value_whose_moved_part_is_reinitialized_ends_whole_behind_its_flag() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let owner = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);
        let part = body.part(&owner, 0);

        let [entry, whole, partly, join] = [body.block(), body.block(), body.block(), body.block()];

        body.store(entry, &owner, MirOperand::Copy(parameter.clone()));
        body.end(entry, branch(&parameter, MirEdge::new(whole, []), MirEdge::new(partly, [])));
        body.store(whole, &sink, MirOperand::Move(owner.clone()));
        body.end(whole, goto(join));
        body.store(partly, &sink, MirOperand::Move(part.clone()));
        body.store(partly, &part, MirOperand::Copy(parameter));
        body.end(partly, goto(join));
        body.end(join, RETURN);

        assert_eq!(
            cleanup(&body.finish(entry), join, &owner),
            PathCleanup::Whole(ValueEnd::Flagged)
        );
    }

    fn order_before_terminator(
        body: &(MirUnit, SemanticValueStore),
        block: MirBlockId,
        owners: &[&MirPlace],
    ) -> Vec<MirStorageId> {
        order_with_carriers(body, block, owners, &|_| true)
    }

    fn order_with_carriers(
        (unit, values): &(MirUnit, SemanticValueStore),
        block: MirBlockId,
        owners: &[&MirPlace],
        carries_borrows: &dyn Fn(TypeId) -> bool,
    ) -> Vec<MirStorageId> {
        let facts = BodyFacts::new(unit);
        let loans = Loans::new(unit, &facts, values, rules(carries_borrows));
        let analysis = LoanAnalysis::new(unit, &facts, &loans);
        let results = solve_forward(unit, &facts, &analysis);
        let owners = owners.iter().map(|owner| owner.storage()).collect::<Vec<_>>();
        let mut order = None;

        results.replay(&analysis, unit, block, |location, state| {
            if location == BodyLocation::Terminator(block) {
                order = Some(cleanup_order(&loans, state, &owners));
            }
        });

        order.expect("the block's terminator is replayed")
    }

    #[test]
    fn owners_that_seem_to_borrow_each_other_end_in_reverse_declaration_order() {
        // The call may store each borrow in the other owner, so each seems to hold a borrow of the other.
        let mut body = Body::new();

        let [first, second] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();
        let first_access = body.borrow(entry, BorrowKind::Mutable, &first);
        let second_access = body.borrow(entry, BorrowKind::Mutable, &second);

        body.call(
            entry,
            [
                MirOperand::Value(first_access),
                MirOperand::Value(second_access),
            ],
        );

        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(
            order_before_terminator(&body, entry, &[&first, &second]),
            [second.storage(), first.storage()]
        );
    }

    #[test]
    fn results_that_cannot_carry_a_borrow_link_no_owners() {
        // Each call returns a count computed with one owner and hands it to a call that changes the other, as a buffer
        // and a list of offsets into it do.
        let mut body = Body::new();

        let count = body
            .values
            .intern_type(bray_symbols::TypeData::tuple([body.ty]))
            .expect("the count type interns");

        let [first, second] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();
        let first_access = body.borrow(entry, BorrowKind::Mutable, &first);
        let first_count = body.call_returning(entry, [MirOperand::Value(first_access)], count);
        let second_access = body.borrow(entry, BorrowKind::Mutable, &second);

        body.call(
            entry,
            [
                MirOperand::Value(second_access),
                MirOperand::Value(first_count),
            ],
        );

        let second_again = body.borrow(entry, BorrowKind::Mutable, &second);
        let second_count = body.call_returning(entry, [MirOperand::Value(second_again)], count);
        let first_again = body.borrow(entry, BorrowKind::Mutable, &first);

        body.call(
            entry,
            [
                MirOperand::Value(first_again),
                MirOperand::Value(second_count),
            ],
        );

        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(
            order_with_carriers(&body, entry, &[&first, &second], &|ty| ty != count),
            [second.storage(), first.storage()]
        );
    }

    #[test]
    fn a_borrow_that_came_in_with_an_input_orders_no_owners() {
        // The borrow leads to storage of the caller, so the input that it came from can end before the one that got it.
        let mut body = Body::new();

        let [first, second] = [
            body.storage(MirStorageKind::Parameter(0)),
            body.storage(MirStorageKind::Parameter(1)),
        ];

        let entry = body.block();

        body.store(entry, &first, MirOperand::Copy(second.clone()));
        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(
            order_before_terminator(&body, entry, &[&first, &second]),
            [second.storage(), first.storage()]
        );
    }

    #[test]
    fn owners_without_borrows_between_them_end_in_reverse_declaration_order() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [first, second] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();

        body.store(entry, &first, MirOperand::Copy(parameter.clone()));
        body.store(entry, &second, MirOperand::Copy(parameter));
        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(
            order_before_terminator(&body, entry, &[&first, &second]),
            [second.storage(), first.storage()]
        );
    }

    #[test]
    fn an_owner_that_holds_a_borrow_of_a_later_owner_ends_first() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [holder, reference, borrowed] = [
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
            body.storage(MirStorageKind::Local),
        ];

        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter));

        let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &reference, MirOperand::Value(borrow));

        let through = body.borrow(entry, BorrowKind::Shared, &reference);

        body.store(entry, &holder, MirOperand::Value(through));
        body.end(entry, RETURN);

        let body = body.finish_with_constants(entry);

        assert_eq!(
            order_before_terminator(&body, entry, &[&holder, &borrowed]),
            [holder.storage(), borrowed.storage()]
        );

        assert_eq!(
            order_before_terminator(&body, entry, &[&holder, &reference, &borrowed]),
            [holder.storage(), reference.storage(), borrowed.storage()]
        );
    }
}
