use bray_ir::{MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::BorrowKind;

use super::super::dense::{DenseRows, DenseSet};
use super::places::{Holder, Loan, LoanId, Loans};

/// The loans that one value may hold.
#[derive(Clone)]
pub(super) struct Held {
    /// The borrows that the value itself contains, and those that they were derived from.
    pub(super) own: DenseSet<LoanId>,
    /// The borrows that code reaches through the references in the value, as far as no storage of the body tells. For a
    /// future, they are the borrows that its completion value may hold.
    pub(super) inside: DenseSet<LoanId>,
}

impl Held {
    pub(super) fn nothing(loans: &Loans<'_>) -> Self {
        Self {
            own: DenseSet::empty(loans.len()),
            inside: DenseSet::empty(loans.len()),
        }
    }

    /// Returns what a value holds that may hold each loan in `loans`, both itself and inside.
    pub(super) fn anywhere(loans: DenseSet<LoanId>) -> Self {
        Self { own: loans.clone(), inside: loans }
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.own.union_with(&other.own);
        self.inside.union_with(&other.inside);
    }
}

/// What a callee gets from the body through one input.
pub(super) struct HandedOver {
    /// The position of the input in the declaration.
    pub(super) position: u32,
    /// The loans of the input itself, without what lies inside what it borrows.
    pub(super) own: DenseSet<LoanId>,
    /// The loans that the input holds.
    pub(super) leads_to: DenseSet<LoanId>,
    /// The loans that the callee may store in what it can change.
    pub(super) passed_on: DenseSet<LoanId>,
    /// Whether the callee can store a borrow that the body can name in what the input leads to.
    pub(super) stores_named: bool,
    /// Whether the callee may change what the input leads to at all.
    pub(super) is_changed: bool,
}

/// Which loans each storage and value may hold at one point of a body.
///
/// A holder holds a loan when its value may contain the borrow or a value derived from it, or when its references may
/// lead to such a value. A loan is active where some live holder holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanState {
    pub(super) own: DenseRows<LoanId>,
    pub(super) inside: DenseRows<LoanId>,
    /// The loans that the body, or a callee for it, may have stored in storage of a caller or of the program.
    stored_outside: DenseSet<LoanId>,
}

impl LoanState {
    pub(super) fn empty(loans: &Loans<'_>) -> Self {
        Self {
            own: DenseRows::empty(loans.holders.len(), loans.len()),
            inside: DenseRows::empty(loans.inside_rows.iter().flatten().count(), loans.len()),
            stored_outside: DenseSet::empty(loans.len()),
        }
    }

    /// Returns what the inputs hold when the body starts.
    pub(super) fn entry(loans: &Loans<'_>) -> Self {
        let mut state = Self::empty(loans);

        for (storage, own, inside) in &loans.inputs {
            let mut held = Held::nothing(loans);

            held.own.insert(*own);

            if let Some(inside) = inside {
                held.inside.insert(*inside);
            }

            state.set_row(loans, loans.storage_row(*storage), &held);
        }

        state
    }

    /// Adds every loan of another state and returns whether this one changed.
    pub(super) fn union_with(&mut self, other: &Self) -> bool {
        let own = self.own.union_with(&other.own);
        let inside = self.inside.union_with(&other.inside);

        self.stored_outside.union_with(&other.stored_outside) || own || inside
    }

    /// Returns the same state before anything was stored outside.
    pub(super) fn with_nothing_outside(&self) -> Self {
        let mut state = self.clone();

        state.stored_outside.clear();

        state
    }

    /// Returns the loans that the body, or a callee for it, may have stored in storage of a caller or of the program.
    pub(in crate::body) const fn stored_outside(&self) -> &DenseSet<LoanId> {
        &self.stored_outside
    }

    fn may_hold(&self, loans: &Loans<'_>, row: usize, loan: LoanId) -> bool {
        self.own.contains(row, loan) || loans.inside_rows[row].is_some_and(|row| self.inside.contains(row, loan))
    }

    pub(super) fn add_row_to(&self, loans: &Loans<'_>, row: Option<usize>, into: &mut Held) {
        let Some(row) = row else {
            return;
        };

        self.own.add_row_to(row, &mut into.own);

        if let Some(row) = loans.inside_rows[row] {
            self.inside.add_row_to(row, &mut into.inside);
        }
    }

    fn add_to_row(&mut self, loans: &Loans<'_>, row: Option<usize>, held: &Held) {
        let Some(row) = row else {
            return;
        };

        let (own, inside) = loans.takes_named[row];

        self.own.add_to_row(row, &loans.taken_in(&held.own, own));

        if let Some(row) = loans.inside_rows[row] {
            self.inside.add_to_row(row, &loans.taken_in(&held.inside, inside));
        }
    }

    pub(super) fn set_row(&mut self, loans: &Loans<'_>, row: Option<usize>, held: &Held) {
        let Some(row) = row else {
            return;
        };

        let (own, inside) = loans.takes_named[row];

        self.own.set_row(row, &loans.taken_in(&held.own, own));

        if let Some(row) = loans.inside_rows[row] {
            self.inside.set_row(row, &loans.taken_in(&held.inside, inside));
        }
    }

    /// Adds the loans that some live value may hold, and those stored outside the body.
    pub(in crate::body) fn add_active_loans(
        &self,
        loans: &Loans<'_>,
        is_live: impl Fn(Holder) -> bool,
        into: &mut DenseSet<LoanId>,
    ) {
        for (row, _) in loans.holders.iter().enumerate().filter(|(_, holder)| is_live(**holder)) {
            self.own.add_row_to(row, into);

            if let Some(row) = loans.inside_rows[row] {
                self.inside.add_row_to(row, into);
            }
        }

        into.union_with(&self.stored_outside);
    }

    /// Returns what keeps a loan active while the body still uses it.
    ///
    /// That is everything that may hold the loan. A storage that holds it is in use as long as the storage is borrowed,
    /// so what may hold such a borrow counts too.
    pub(in crate::body) fn holders(&self, loans: &Loans<'_>, loan: LoanId) -> Vec<Holder> {
        let mut holders = Vec::new();
        let mut seen = DenseSet::empty(loans.len());
        let mut pending = vec![loan];

        seen.insert(loan);

        while let Some(loan) = pending.pop() {
            for (row, holder) in loans.holders.iter().enumerate() {
                if !self.may_hold(loans, row, loan) {
                    continue;
                }

                holders.push(*holder);

                let Holder::Storage(storage) = holder else {
                    continue;
                };

                for around in loans.borrowing(*storage) {
                    if loans.loan(*around).carries_borrows() && !seen.contains(*around) {
                        seen.insert(*around);
                        pending.push(*around);
                    }
                }
            }
        }

        holders
    }

    pub(super) fn storage(&self, loans: &Loans<'_>, storage: MirStorageId) -> Held {
        let mut held = Held::nothing(loans);

        self.add_row_to(loans, loans.storage_row(storage), &mut held);

        held
    }

    /// Adds the loans a storage may hold to `into`.
    pub(in crate::body) fn add_storage_loans(
        &self,
        loans: &Loans<'_>,
        storage: MirStorageId,
        into: &mut DenseSet<LoanId>,
    ) {
        let held = self.storage(loans, storage);

        into.union_with(&held.own);
        into.union_with(&held.inside);
    }

    /// Returns the loans that point into the storage of an input although an `isolated(...)` postcondition of the body's
    /// declaration says that nothing the other input reaches does, with the position of that input. For what lies
    /// outside the program it takes everything stored outside the body, which includes the storage of callers.
    pub(in crate::body) fn broken_isolations(&self, loans: &Loans<'_>) -> Vec<(LoanId, u32)> {
        let mut broken = Vec::new();

        for (position, storage, from) in loans.isolations() {
            let reached = from.map_or_else(
                || self.stored_outside.clone(),
                |from| {
                    let held = self.storage(loans, from);
                    let mut reached = self.reached_through(loans, &held);

                    reached.union_with(&held.inside);

                    reached
                },
            );

            broken.extend(
                reached
                    .iter()
                    .filter(|loan| loans.points_into_input(*loan, position, storage))
                    .map(|loan| (loan, position)),
            );
        }

        broken
    }

    /// Returns the loans that code may reach through the references in a value, without those of the value itself.
    pub(super) fn reached_through(&self, loans: &Loans<'_>, held: &Held) -> DenseSet<LoanId> {
        let mut reached = held.inside.clone();
        let mut seen = held.own.clone();

        seen.union_with(&held.inside);

        let mut pending = seen.iter().collect::<Vec<_>>();

        while let Some(loan) = pending.pop() {
            let place = loans.loan(loan).place();
            let around = self.storage(loans, place.storage());

            if loans.leaves_out_pointer(loan) {
                reached.union_with(&around.inside);

                continue;
            }

            // Behind a reference lies what the reference leads to, not the reference itself.
            if !loans.loan(loan).is_behind_reference() {
                reached.union_with(&around.own);
            }

            reached.union_with(&around.inside);

            for loan in around.own.iter().chain(around.inside.iter()) {
                if !seen.contains(loan) {
                    seen.insert(loan);
                    pending.push(loan);
                }
            }
        }

        reached
    }

    /// Adds what the storage borrowed by each loan in `held` holds, until nothing changes.
    pub(in crate::body) fn close_over_referents(&self, loans: &Loans<'_>, held: &mut DenseSet<LoanId>) {
        let mut pending = held.iter().collect::<Vec<_>>();
        let mut reached = DenseSet::empty(loans.len());

        while let Some(loan) = pending.pop() {
            self.referent_loans(loans, loan, &mut reached);

            for loan in reached.iter().filter(|loan| !held.contains(*loan)).collect::<Vec<_>>() {
                held.insert(loan);
                pending.push(loan);
            }
        }
    }

    /// Puts the loans that the storage of a loan's place holds in an empty set. A loan of a part of an input that the
    /// body's declaration names depends on that part, not on the whole input.
    pub(in crate::body) fn referent_loans(&self, loans: &Loans<'_>, loan: LoanId, into: &mut DenseSet<LoanId>) {
        let place = loans.loan(loan).place();

        into.clear();
        self.add_storage_loans(loans, place.storage(), into);
        loans.narrow_to_part(place.storage(), place.projections(), into);
    }

    /// Returns the loans of the body that code can write through when it gets what holds the loans in `held`. Those are
    /// the mutable loans it reaches, and when the code `passes_shared` borrows, the shared ones whose storage it can
    /// change through them.
    pub(in crate::body) fn writable(
        &self,
        loans: &Loans<'_>,
        held: &DenseSet<LoanId>,
        passes_shared: bool,
    ) -> Box<[LoanId]> {
        self.reachable(loans, held, |loan| {
            loan.kind() == BorrowKind::Mutable || passes_shared && (loans.rules.changes_shared)(loan.place().ty())
        })
        .iter()
        .filter(|loan| loans.loan(*loan).is_made_by_body())
        .collect()
    }

    /// Returns the mutable loans that code reaches when it gets what holds the loans in `held`.
    ///
    /// Nothing changes behind a shared borrow, so a mutable borrow that only a shared one leads to doesn't count.
    pub(in crate::body) fn mutable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        self.reachable(loans, held, |loan| loan.kind() == BorrowKind::Mutable)
    }

    /// Returns the loans that code can store a borrow through when it gets what holds the loans in `held`. Those are
    /// the mutable loans it reaches, and the shared ones whose storage has guarded storage that can take in a borrow.
    fn changeable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        self.reachable(loans, held, |loan| {
            loan.kind() == BorrowKind::Mutable || (loans.rules.guards_borrows)(loan.place().ty())
        })
    }

    /// Returns the loans that `follows` accepts and that code reaches through such loans alone when it gets what holds
    /// the loans in `held`.
    fn reachable(
        &self,
        loans: &Loans<'_>,
        held: &DenseSet<LoanId>,
        follows: impl Fn(&Loan) -> bool,
    ) -> DenseSet<LoanId> {
        let followed = |loan: &LoanId| follows(loans.loan(*loan));

        let mut found = DenseSet::empty(loans.len());
        let mut pending = held.iter().filter(followed).collect::<Vec<_>>();
        let mut reached = DenseSet::empty(loans.len());

        while let Some(loan) = pending.pop() {
            if found.contains(loan) {
                continue;
            }

            found.insert(loan);
            self.referent_loans(loans, loan, &mut reached);
            pending.extend(reached.iter().filter(followed));
        }

        found
    }

    /// Records what a callee may store behind the mutable borrows in its inputs.
    ///
    /// It can't store a borrow from an input in what that same borrow leads to, because the borrow would outlive its own
    /// storage. What another input leads to can take it in, also when both borrow from one storage. An `isolated(...)`
    /// postcondition, given as the positions of the two inputs, says that the callee stores nothing that points into the
    /// first input in what the second one leads to.
    pub(super) fn store_by_callee(
        &mut self,
        loans: &Loans<'_>,
        inputs: &[HandedOver],
        isolated: &[(u32, Option<u32>)],
    ) {
        let mut stored = Vec::new();

        for (target, into) in inputs.iter().enumerate().filter(|(_, into)| into.is_changed) {
            let written = self
                .changeable(loans, &into.leads_to)
                .iter()
                .filter(|loan| loans.loan(*loan).carries_borrows())
                .collect::<Vec<_>>();

            if written.is_empty() {
                continue;
            }

            for (source, from) in inputs.iter().enumerate() {
                let mut passed_on = loans.taken_in(&from.passed_on, into.stores_named);

                if isolated.contains(&(from.position, Some(into.position))) {
                    passed_on.to_mut().subtract(&from.own);
                }

                for loan in passed_on.iter() {
                    let mut held = DenseSet::empty(loans.len());

                    held.insert(loan);

                    let leads_to = (source == target).then(|| {
                        let mut leads_to = held.clone();

                        self.close_over_referents(loans, &mut leads_to);

                        leads_to
                    });

                    for written in &written {
                        if leads_to.as_ref().is_some_and(|leads_to| leads_to.contains(*written)) {
                            continue;
                        }

                        let target = loans.loan(*written);

                        if loans.is_outside(*written) {
                            self.stored_outside.union_with(&loans.taken_in(&held, target.takes_named()));
                        }

                        stored.push((target.place().storage(), target.is_behind_reference(), loan));
                    }
                }
            }
        }

        stored.sort_unstable();
        stored.dedup();

        for (target, is_behind, loan) in stored {
            let mut held = DenseSet::empty(loans.len());

            held.insert(loan);

            self.hold_in_place(loans, target, is_behind, &Held::anywhere(held));
        }
    }

    /// Records a write of `written` behind a reference in a storage, after that many references.
    pub(super) fn write_behind(&mut self, loans: &Loans<'_>, storage: MirStorageId, references: usize, written: &Held) {
        let held = self.storage(loans, storage);
        let mut reached = held.own;

        if references > 1 {
            reached.union_with(&held.inside);
            self.close_over_referents(loans, &mut reached);
        }

        self.hold_in_place(loans, storage, true, written);

        for loan in reached.iter() {
            let target = loans.loan(loan);

            if !target.carries_borrows() {
                continue;
            }

            if loans.is_outside(loan) {
                self.stored_outside
                    .union_with(&loans.taken_in(&written.own, target.takes_named()));
            }

            self.hold_in_place(loans, target.place().storage(), target.is_behind_reference(), written);
        }
    }

    /// Adds `held` to what a storage holds, or to what the references in the storage lead to.
    pub(super) fn hold_in_place(&mut self, loans: &Loans<'_>, storage: MirStorageId, is_behind: bool, held: &Held) {
        if is_behind {
            let mut inside = held.inside.clone();

            inside.union_with(&held.own);

            let held = Held { own: DenseSet::empty(loans.len()), inside };

            self.add_to_row(loans, loans.storage_row(storage), &held);
        } else {
            self.add_to_row(loans, loans.storage_row(storage), held);
        }
    }

    /// Replaces a storage's whole value.
    ///
    /// Loans through the old value's reference borrow from storage the new value no longer reaches, so they end. A
    /// value that still borrows from that storage also holds the loan the reference came from.
    pub(super) fn replace(&mut self, loans: &Loans<'_>, storage: MirStorageId, value: &Held) {
        self.set_row(loans, loans.storage_row(storage), value);

        for loan in loans.borrowing(storage) {
            if loans.loan(*loan).is_behind_reference() {
                self.own.remove(*loan);
                self.inside.remove(*loan);
            }
        }
    }
}

/// Returns whether projections step through a reference.
pub(in crate::body) fn is_behind_reference(projections: &[MirProjection]) -> bool {
    reference_depth(projections) > 0
}

/// Returns how many references projections step through.
pub(in crate::body) fn reference_depth(projections: &[MirProjection]) -> usize {
    projections
        .iter()
        .filter(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
        .count()
}
