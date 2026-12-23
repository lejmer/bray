use std::collections::BTreeSet;

use bray_ir::{MirBlockId, MirOperand, MirPlaceEffect, MirProjection, MirStorageId, MirTerminatorKind, MirUnit};
use bray_symbols::BorrowKind;

use super::accesses::planned_access;
use super::apart::{Overlap, overlap_by_shape};
use super::dataflow::{BackwardResults, BodyLocation, ForwardAnalysis, ForwardResults, solve_backward};
use super::facts::BodyFacts;
use super::liveness::{LivenessAnalysis, LivenessState};
use super::loans::{Holder, Loan, LoanAnalysis, LoanId, LoanState, Loans, is_behind_reference};
use super::reached::ReachedPlace;

/// An access to a place that an active loan forbids.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LoanConflict {
    /// Where the access happens.
    pub(super) location: BodyLocation,
    /// The active loan the access conflicts with.
    pub(super) loan: LoanId,
    /// The accessed storage.
    pub(super) storage: MirStorageId,
    /// The projections from the storage to the accessed place.
    pub(super) projections: Box<[MirProjection]>,
    /// What the access does to the place.
    pub(super) effect: MirPlaceEffect,
}

/// What the active loans of a body forbid.
#[derive(Default)]
pub(super) struct LoanConflicts {
    /// The accesses that conflict with an active loan. An access to storage that a loan outlives is none of them.
    pub(super) accesses: Vec<LoanConflict>,
    /// The loans that are still active when control leaves the scope of the storage that they borrow, or after a call got
    /// the value in it.
    pub(super) outliving: BTreeSet<LoanId>,
    /// Which storage and values the body may still read, when something in the body needed to know.
    live: Option<BackwardResults<LivenessState>>,
}

impl LoanConflicts {
    /// Returns whether something that may hold a loan can still be used after a block starts.
    pub(super) fn is_in_use_at_start(
        &self,
        loans: &Loans<'_>,
        held: &ForwardResults<LoanState>,
        loan: LoanId,
        block: MirBlockId,
    ) -> bool {
        let live = self
            .live
            .as_ref()
            .expect("a body with a conflict knows what it may still read")
            .entry(block);

        held.entry(block).holders(loans, loan).iter().any(|holder| live.is_live(holder))
    }
}

/// Something that a loan forbids if it is active at a point.
struct Suspect {
    point: Point,
    loan: LoanId,
    /// The access, or nothing for the end of the storage.
    access: Option<LoanConflict>,
}

/// The point of a block at which a loan must be active to forbid an access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Point {
    /// Before the operation with this index, or before the terminator when no operation has it.
    Before(usize),
    /// On the edge to the successor with this index.
    Edge(usize),
}

/// Finds every access that conflicts with a loan active at its location, and every loan that outlives its storage.
///
/// An access that reads its place conflicts with the loans active before it. An access that writes or ends its place
/// conflicts with the loans still active after it, because the operation reads its operands before it writes. Ending a
/// value counts as a use of the loans it holds when `end_reads` says its cleanup can observe it. The end itself is no
/// access. It belongs to the end of a scope or to a write that replaces the value, and those are looked at.
///
/// Most accesses reach no borrowed storage, so only the blocks with one that does need the loans and the liveness of
/// each of their points.
pub(super) fn loan_conflicts(
    unit: &MirUnit,
    facts: &BodyFacts,
    loans: &Loans<'_>,
    held: &ForwardResults<LoanState>,
    end_reads: &dyn Fn(MirStorageId) -> bool,
) -> LoanConflicts {
    let suspects = facts
        .order()
        .iter()
        .map(|block| (*block, suspects(unit, facts, loans, *block)))
        .filter(|(_, suspects)| !suspects.is_empty())
        .collect::<Vec<_>>();

    if suspects.is_empty() {
        return LoanConflicts::default();
    }

    let liveness = LivenessAnalysis::new(unit, loans, end_reads);
    let live = solve_backward(unit, facts, &liveness);
    let analysis = LoanAnalysis::new(unit, facts, loans);
    let mut conflicts = LoanConflicts::default();

    for (block, suspects) in suspects {
        let holders = holders(unit, loans, &analysis, held, block, &suspects);
        let active = active(unit, facts, &liveness, &live, block, &suspects, &holders);

        for (suspect, _) in suspects.into_iter().zip(active).filter(|(_, active)| *active) {
            match suspect.access {
                Some(access) => conflicts.accesses.push(access),
                None => {
                    conflicts.outliving.insert(suspect.loan);
                }
            }
        }
    }

    // A loop that borrows its own storage would report both the end of the storage and the write that starts it again.
    conflicts.accesses.retain(|access| !conflicts.outliving.contains(&access.loan));
    conflicts.live = Some(live);

    conflicts
}

/// Returns what a block does that a loan forbids if the loan is active at the given point.
fn suspects(unit: &MirUnit, facts: &BodyFacts, loans: &Loans<'_>, block: MirBlockId) -> Vec<Suspect> {
    let mut suspects = Vec::new();
    let mut handed_over = Vec::new();
    let mut reached = Vec::new();

    let mut check = |location, point, storage, projections: &[MirProjection], effect| {
        // The access to the elements comes right after their number is read.
        if matches!(effect, MirPlaceEffect::End | MirPlaceEffect::Measure) {
            return;
        }

        let (named, inside) = facts.move_paths().named(storage, projections);

        for loan in loans.borrowing(named) {
            if forbids(loans.loan(*loan), &inside, effect) {
                suspects.push(Suspect {
                    point,
                    loan: *loan,
                    access: Some(LoanConflict {
                        location,
                        loan: *loan,
                        storage,
                        projections: projections.into(),
                        effect,
                    }),
                });
            }
        }
    };

    let data = unit
        .block(block)
        .unwrap_or_else(|| panic!("ordered {block:?} belongs to its body"));

    for (index, id) in data.operations().iter().enumerate() {
        let operation = unit
            .operation(*id)
            .unwrap_or_else(|| panic!("MIR block lists missing operation {id:?}"));

        let creates_loan = operation.result().is_some_and(|result| loans.created_by(result).is_some());

        operation.kind().for_each_place_effect(|storage, projections, effect| {
            // Lowering makes a pointer to a place with a borrow that creates no loan. The access itself goes through
            // the pointer.
            if matches!(effect, MirPlaceEffect::Borrow(_)) && !creates_loan {
                return;
            }

            let point = Point::Before(index + usize::from(!reads(effect)));

            check(BodyLocation::Operation(*id), point, storage, projections, effect);
        });

        // Whoever can still change what leads to a place must not do so while the body uses it.
        if let Some(place) = ReachedPlace::of(unit, facts, *id, operation.kind()) {
            reached.extend(loans.borrowing(place.storage).iter().filter_map(|id| {
                let loan = loans.loan(*id);
                let borrowed = loan.place();

                let changes_owner = loan.kind() == BorrowKind::Mutable
                    && place.overlap_of_owner(borrowed.storage(), borrowed.projections()) != Overlap::Apart;

                changes_owner.then(|| Suspect {
                    point: Point::Before(index),
                    loan: *id,
                    access: Some(LoanConflict {
                        location: BodyLocation::Operation(place.made),
                        loan: *id,
                        storage: place.pointer,
                        projections: Box::default(),
                        effect: MirPlaceEffect::Read,
                    }),
                })
            }));
        }

        // A call gets an argument that a later default borrows from. The borrow may last as long as the call.
        operation.kind().for_each_operand(|operand| {
            if let MirOperand::Move(place) = operand
                && planned_access(unit, BodyLocation::Operation(*id), place.storage(), place.projections()).is_none()
            {
                handed_over.push((Point::Before(index + 1), place.storage()));
            }
        });
    }

    let location = BodyLocation::Terminator(block);
    let last = Point::Before(data.operations().len());

    data.terminator().kind().for_each_place_effect(|storage, projections, effect| {
        check(location, last, storage, projections, effect);
    });

    for_each_indexed_successor(data.terminator().kind(), |index, successor| {
        successor.for_each_place_effect(|storage, projections, effect| {
            let point = if reads(effect) {
                last
            } else {
                Point::Edge(index)
            };

            check(location, point, storage, projections, effect);
        });
    });

    suspects.extend(reached);

    let ends = unit.scope_ends(block).iter().flat_map(|end| {
        end.storages()
            .iter()
            .map(move |storage| (Point::Before(end.position()), *storage))
    });

    for (point, storage) in handed_over.into_iter().chain(ends) {
        for loan in loans.borrowing(storage) {
            if forbids(loans.loan(*loan), &[], MirPlaceEffect::End) && !loans.survives_end(*loan) {
                suspects.push(Suspect { point, loan: *loan, access: None });
            }
        }
    }

    suspects
}

/// Returns what may hold the loan of each suspect at its point.
fn holders(
    unit: &MirUnit,
    loans: &Loans<'_>,
    analysis: &LoanAnalysis<'_>,
    held: &ForwardResults<LoanState>,
    block: MirBlockId,
    suspects: &[Suspect],
) -> Vec<Vec<Holder>> {
    let mut holders = vec![Vec::new(); suspects.len()];

    let mut collect = |point, state: &LoanState| {
        for (holders, suspect) in holders.iter_mut().zip(suspects).filter(|(_, suspect)| suspect.point == point) {
            holders.extend(state.holders(loans, suspect.loan));
        }
    };

    let mut index = 0;

    held.replay(analysis, unit, block, |location, state| {
        collect(Point::Before(index), state);
        index += 1;

        if let BodyLocation::Terminator(block) = location {
            let terminator = unit.block(block).expect("a replayed block belongs to its body").terminator();

            for_each_indexed_successor(terminator.kind(), |edge, successor| {
                if suspects.iter().any(|suspect| suspect.point == Point::Edge(edge)) {
                    let mut state = state.clone();

                    analysis.apply_edge(&mut state, block, &successor);
                    collect(Point::Edge(edge), &state);
                }
            });
        }
    });

    holders
}

/// Returns whether some holder of each suspect's loan is live at its point.
fn active(
    unit: &MirUnit,
    facts: &BodyFacts,
    analysis: &LivenessAnalysis<'_>,
    live: &BackwardResults<LivenessState>,
    block: MirBlockId,
    suspects: &[Suspect],
    holders: &[Vec<Holder>],
) -> Vec<bool> {
    let mut active = vec![false; suspects.len()];

    let mut decide = |point, state: &LivenessState| {
        for (index, _) in suspects.iter().enumerate().filter(|(_, suspect)| suspect.point == point) {
            active[index] = holders[index].iter().any(|holder| state.is_live(holder));
        }
    };

    let data = unit.block(block).expect("a checked block belongs to its body");

    for_each_indexed_successor(data.terminator().kind(), |edge, successor| {
        decide(Point::Edge(edge), live.entry(successor.target()));
    });

    let mut remaining = data.operations().len() + 1;

    live.replay(analysis, unit, facts, block, |_, state| {
        remaining -= 1;

        decide(Point::Before(remaining), state);
    });

    active
}

pub(super) fn for_each_indexed_successor<'unit>(
    terminator: &'unit MirTerminatorKind,
    mut visit: impl FnMut(usize, bray_ir::MirSuccessor<'unit>),
) {
    let mut index = 0;

    terminator.for_each_successor_edge(|successor| {
        visit(index, successor);
        index += 1;
    });
}

/// Returns whether an effect uses the place's current value, so it happens before the operation's writes.
pub(super) const fn reads(effect: MirPlaceEffect) -> bool {
    matches!(
        effect,
        MirPlaceEffect::Read | MirPlaceEffect::Move | MirPlaceEffect::Borrow(_) | MirPlaceEffect::Update
    )
}

/// Returns whether an active loan of a storage conflicts with an access to a place in that storage.
fn forbids(loan: &Loan, projections: &[MirProjection], effect: MirPlaceEffect) -> bool {
    let borrowed = loan.place().projections();

    // What the program knows about the positions of elements is looked at where the access is rejected.
    if overlap_by_shape(borrowed, projections) == Overlap::Apart {
        return false;
    }

    let replaces_reference = matches!(
        effect,
        MirPlaceEffect::Initialize | MirPlaceEffect::Assign | MirPlaceEffect::End
    ) && is_behind_reference(&borrowed[projections.len().min(borrowed.len())..])
        && projections.len() <= borrowed.len();

    if replaces_reference {
        // Writing or ending a reference leaves the storage it reaches alone.
        return false;
    }

    match loan.kind() {
        BorrowKind::Mutable => true,
        BorrowKind::Shared => !matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(BorrowKind::Shared)),
    }
}

#[cfg(test)]
mod tests {
    use bray_ir::{MirBlockId, MirEdge, MirOperand, MirPlace, MirPlaceEffect, MirStorageId, MirStorageKind};
    use bray_symbols::BorrowKind;

    use super::{LoanConflicts, loan_conflicts};
    use crate::body::dataflow::solve_forward;
    use crate::body::facts::BodyFacts;
    use crate::body::loans::{LoanAnalysis, Loans};
    use crate::body::test_support::{Body, RETURN, branch, goto, rules};

    fn all_conflicts(body: Body, entry: MirBlockId) -> LoanConflicts {
        let (unit, values) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = Loans::new(&unit, &facts, &values, rules(&|_| true));
        let held = solve_forward(&unit, &facts, &LoanAnalysis::new(&unit, &facts, &loans));

        loan_conflicts(&unit, &facts, &loans, &held, &|_| false)
    }

    fn conflicts(body: Body, entry: MirBlockId) -> Vec<(MirStorageId, MirPlaceEffect)> {
        all_conflicts(body, entry)
            .accesses
            .into_iter()
            .map(|conflict| (conflict.storage, conflict.effect))
            .collect()
    }

    /// Builds a body with a parameter, the storage it borrows, and a holder for the borrow.
    fn body() -> (Body, MirPlace, MirPlace, MirPlace, MirPlace) {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let borrowed = body.storage(MirStorageKind::Local);
        let holder = body.storage(MirStorageKind::Local);
        let sink = body.storage(MirStorageKind::Temporary);

        (body, parameter, borrowed, holder, sink)
    }

    #[test]
    fn a_write_conflicts_with_a_shared_loan_only_while_the_loan_is_used() {
        for used_after in [true, false] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let entry = body.block();

            body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

            let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

            body.store(entry, &holder, MirOperand::Value(borrow));
            body.store(entry, &borrowed, MirOperand::Copy(parameter));

            if used_after {
                body.store(entry, &sink, MirOperand::Copy(holder));
            }

            body.end(entry, RETURN);

            let expected = if used_after {
                vec![(borrowed.storage(), MirPlaceEffect::Initialize)]
            } else {
                Vec::new()
            };

            assert_eq!(conflicts(body, entry), expected);
        }
    }

    #[test]
    fn a_loan_used_on_one_path_does_not_restrict_another() {
        for joined in [false, true] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let [entry, using, writing, join] = [body.block(), body.block(), body.block(), body.block()];

            body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

            let borrow = body.borrow(entry, BorrowKind::Mutable, &borrowed);

            body.store(entry, &holder, MirOperand::Value(borrow));
            body.end(entry, branch(&parameter, MirEdge::new(using, []), MirEdge::new(writing, [])));
            body.store(using, &sink, MirOperand::Copy(holder.clone()));
            body.end(using, RETURN);
            body.store(writing, &borrowed, MirOperand::Copy(parameter));

            body.end(
                writing,
                if joined {
                    goto(join)
                } else {
                    RETURN
                },
            );

            body.store(join, &sink, MirOperand::Copy(holder));
            body.end(join, RETURN);

            let expected = if joined {
                vec![(borrowed.storage(), MirPlaceEffect::Initialize)]
            } else {
                Vec::new()
            };

            assert_eq!(conflicts(body, entry), expected);
        }
    }

    #[test]
    fn a_loan_of_one_part_leaves_the_other_parts_free() {
        for (written, conflicting) in [(Some(1), false), (Some(0), true), (None, true)] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let entry = body.block();

            body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

            let borrow = body.borrow(entry, BorrowKind::Mutable, &body.part(&borrowed, 0));

            body.store(entry, &holder, MirOperand::Value(borrow));

            let target = written.map_or_else(|| borrowed.clone(), |ordinal| body.part(&borrowed, ordinal));

            body.store(entry, &target, MirOperand::Copy(parameter));
            body.store(entry, &sink, MirOperand::Copy(holder));
            body.end(entry, RETURN);

            let expected = if conflicting {
                vec![(borrowed.storage(), MirPlaceEffect::Initialize)]
            } else {
                Vec::new()
            };

            assert_eq!(conflicts(body, entry), expected);
        }
    }

    #[test]
    fn a_holder_that_gets_a_new_borrow_stops_holding_the_old_one() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let other = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &other, MirOperand::Copy(parameter.clone()));

        let first = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &holder, MirOperand::Value(first));
        body.store(entry, &sink, MirOperand::Copy(holder.clone()));

        let second = body.borrow(entry, BorrowKind::Shared, &other);

        body.store(entry, &holder, MirOperand::Value(second));
        body.store(entry, &borrowed, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Copy(holder));
        body.end(entry, RETURN);

        assert_eq!(conflicts(body, entry), []);
    }

    #[test]
    fn a_loan_outlives_the_scope_of_its_storage_only_while_it_is_used() {
        for used_after in [true, false] {
            let (mut body, parameter, borrowed, holder, sink) = body();

            let entry = body.block();

            body.store(entry, &borrowed, MirOperand::Copy(parameter));

            let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

            body.store(entry, &holder, MirOperand::Value(borrow));
            body.store(entry, &sink, MirOperand::Copy(holder.clone()));
            body.end_scope(entry, &[&borrowed]);

            if used_after {
                body.store(entry, &sink, MirOperand::Copy(holder));
            }

            body.end(entry, RETURN);

            let found = all_conflicts(body, entry);

            assert_eq!(found.outliving.len(), usize::from(used_after));
            assert_eq!(found.accesses, []);
        }
    }

    #[test]
    fn a_loan_that_outlives_its_scope_is_not_reported_again_where_the_scope_starts_over() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let [entry, repeated] = [body.block(), body.block()];

        body.store(entry, &holder, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(repeated));
        body.store(repeated, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(repeated, &sink, MirOperand::Copy(holder.clone()));

        let borrow = body.borrow(repeated, BorrowKind::Shared, &borrowed);

        body.store(repeated, &holder, MirOperand::Value(borrow));
        body.end_scope(repeated, &[&borrowed]);

        body.end(
            repeated,
            branch(&parameter, MirEdge::new(repeated, []), MirEdge::new(repeated, [])),
        );

        let found = all_conflicts(body, entry);

        assert_eq!(found.outliving.len(), 1);
        assert_eq!(found.accesses, []);
    }

    #[test]
    fn a_borrow_stored_behind_a_mutable_reference_stays_active_while_its_new_holder_lives() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let container = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &container, MirOperand::Copy(parameter.clone()));

        let reference = body.borrow(entry, BorrowKind::Mutable, &container);

        body.store(entry, &holder, MirOperand::Value(reference));

        let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &body.deref(&holder), MirOperand::Value(borrow));
        body.store(entry, &borrowed, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Copy(container));
        body.end(entry, RETURN);

        assert_eq!(conflicts(body, entry), [(borrowed.storage(), MirPlaceEffect::Initialize)]);
    }

    #[test]
    fn a_loan_made_after_the_first_edge_is_followed() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let [entry, borrowing, writing] = [body.block(), body.block(), body.block()];

        // No loan exists yet when control reaches the second block.
        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.end(entry, goto(borrowing));

        let borrow = body.borrow(borrowing, BorrowKind::Shared, &borrowed);

        body.store(borrowing, &holder, MirOperand::Value(borrow));
        body.end(borrowing, goto(writing));
        body.store(writing, &borrowed, MirOperand::Copy(parameter));
        body.store(writing, &sink, MirOperand::Copy(holder));
        body.end(writing, RETURN);

        assert_eq!(conflicts(body, entry), [(borrowed.storage(), MirPlaceEffect::Initialize)]);
    }

    #[test]
    fn a_callee_can_move_a_borrow_between_the_storage_that_it_reaches() {
        let (mut body, parameter, borrowed, first, sink) = body();

        let second = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));
        body.store(entry, &second, MirOperand::Copy(parameter.clone()));

        let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &first, MirOperand::Value(borrow));

        let arguments = [&first, &second].map(|place| body.borrow(entry, BorrowKind::Mutable, place));

        body.call(entry, arguments.map(MirOperand::Value));
        body.store(entry, &borrowed, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Copy(second));
        body.end(entry, RETURN);

        assert!(conflicts(body, entry).contains(&(borrowed.storage(), MirPlaceEffect::Initialize)));
    }

    #[test]
    fn a_storage_that_holds_a_borrow_is_in_use_while_it_is_borrowed_itself() {
        let (mut body, parameter, borrowed, holder, sink) = body();

        let outer = body.storage(MirStorageKind::Local);
        let entry = body.block();

        body.store(entry, &borrowed, MirOperand::Copy(parameter.clone()));

        let borrow = body.borrow(entry, BorrowKind::Shared, &borrowed);

        body.store(entry, &holder, MirOperand::Value(borrow));

        let around = body.borrow(entry, BorrowKind::Shared, &holder);

        body.store(entry, &outer, MirOperand::Value(around));
        body.store(entry, &borrowed, MirOperand::Copy(parameter));
        body.store(entry, &sink, MirOperand::Copy(outer));
        body.end(entry, RETURN);

        assert_eq!(conflicts(body, entry), [(borrowed.storage(), MirPlaceEffect::Initialize)]);
    }

    #[test]
    fn a_borrow_behind_a_shared_reference_leaves_the_reference_free() {
        for (kind, expected) in [(BorrowKind::Shared, false), (BorrowKind::Mutable, true)] {
            let (mut body, _, borrowed, holder, sink) = body();

            let entry = body.block();
            let reference = body.reference(MirStorageKind::Local, kind);
            let borrow = body.borrow(entry, kind, &borrowed);

            body.store(entry, &reference, MirOperand::Value(borrow));

            let through = body.borrow(entry, BorrowKind::Shared, &body.deref(&reference));

            body.store(entry, &holder, MirOperand::Value(through));

            let around = body.borrow(entry, BorrowKind::Mutable, &reference);

            body.call(entry, [MirOperand::Value(around)]);
            body.store(entry, &sink, MirOperand::Copy(holder));
            body.end(entry, RETURN);

            assert_eq!(
                conflicts(body, entry).contains(&(reference.storage(), MirPlaceEffect::Borrow(BorrowKind::Mutable))),
                expected
            );
        }
    }
}
