use std::collections::BTreeSet;

use bray_ir::{MirProjection, MirProjectionKind, MirStorageId};
use bray_symbols::BorrowKind;

use super::super::dense::{DenseRows, DenseSet};
use super::places::{Holder, LoanId, Loans};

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

/// Which loans each storage and value may hold at one point of a body.
///
/// A holder holds a loan when its value may contain the borrow or a value derived from it, or when its references may
/// lead to such a value. A loan is active where some live holder holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoanState {
    pub(super) own: DenseRows<LoanId>,
    pub(super) inside: DenseRows<LoanId>,
}

impl LoanState {
    pub(super) fn empty(loans: &Loans<'_>) -> Self {
        Self {
            own: DenseRows::empty(loans.holders.len(), loans.len()),
            inside: DenseRows::empty(loans.inside_rows.iter().flatten().count(), loans.len()),
        }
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

        self.own.add_to_row(row, &held.own);

        if let Some(row) = loans.inside_rows[row] {
            self.inside.add_to_row(row, &held.inside);
        }
    }

    pub(super) fn set_row(&mut self, loans: &Loans<'_>, row: Option<usize>, held: &Held) {
        let Some(row) = row else {
            return;
        };

        self.own.set_row(row, &held.own);

        if let Some(row) = loans.inside_rows[row] {
            self.inside.set_row(row, &held.inside);
        }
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

    /// Returns the loans that code may reach through the references in a value, without those of the value itself.
    pub(super) fn reached_through(&self, loans: &Loans<'_>, held: &Held) -> DenseSet<LoanId> {
        let mut reached = held.inside.clone();
        let mut seen = held.own.clone();

        seen.union_with(&held.inside);

        let mut pending = seen.iter().collect::<Vec<_>>();

        while let Some(loan) = pending.pop() {
            let place = loans.loan(loan).place();
            let around = self.storage(loans, place.storage());

            // Behind a reference lies what the reference leads to, not the reference itself.
            if !is_behind_reference(place.projections()) {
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
            reached.clear();
            self.add_storage_loans(loans, loans.loan(loan).place().storage(), &mut reached);

            for loan in reached.iter().filter(|loan| !held.contains(*loan)).collect::<Vec<_>>() {
                held.insert(loan);
                pending.push(loan);
            }
        }
    }

    /// Returns the mutable loans that code can write through when it gets what holds the loans in `held`.
    pub(in crate::body) fn writable(&self, loans: &Loans<'_>, mut held: DenseSet<LoanId>) -> Box<[LoanId]> {
        held = self.mutable(loans, &held);
        self.close_over_referents(loans, &mut held);

        self.mutable(loans, &held).iter().collect()
    }

    fn mutable(&self, loans: &Loans<'_>, held: &DenseSet<LoanId>) -> DenseSet<LoanId> {
        let mut mutable = DenseSet::empty(loans.len());

        for loan in held.iter().filter(|loan| loans.loan(*loan).kind() == BorrowKind::Mutable) {
            mutable.insert(loan);
        }

        mutable
    }

    /// Records what a callee may store behind the mutable borrows in `arguments`, given the loans it may store.
    ///
    /// It can't store a borrow in what that borrow itself reaches, because the borrow would outlive its own storage.
    pub(super) fn store_by_callee(
        &mut self,
        loans: &Loans<'_>,
        arguments: &DenseSet<LoanId>,
        storable: &DenseSet<LoanId>,
    ) {
        let mut reached = arguments.clone();

        self.close_over_referents(loans, &mut reached);

        let targets = reached
            .iter()
            .map(|loan| loans.loan(loan))
            .filter(|loan| loan.kind() == BorrowKind::Mutable && loan.carries_borrows())
            .map(|loan| {
                let place = loan.place();

                (place.storage(), is_behind_reference(place.projections()))
            })
            .collect::<BTreeSet<_>>();

        if targets.is_empty() {
            return;
        }

        let mut stored = Vec::new();

        for loan in storable.iter() {
            let mut held = DenseSet::empty(loans.len());

            held.insert(loan);

            let mut behind = held.clone();

            self.close_over_referents(loans, &mut behind);

            let behind = behind
                .iter()
                .map(|loan| loans.loan(loan).place().storage())
                .collect::<BTreeSet<_>>();

            stored.extend(
                targets
                    .iter()
                    .filter(|(storage, _)| !behind.contains(storage))
                    .map(|target| (*target, held.clone())),
            );
        }

        for ((target, is_behind), held) in stored {
            self.hold_in_place(loans, target, is_behind, &Held::anywhere(held));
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
            if is_behind_reference(loans.loan(*loan).place().projections()) {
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
pub(super) fn reference_depth(projections: &[MirProjection]) -> usize {
    projections
        .iter()
        .filter(|projection| matches!(projection.kind(), MirProjectionKind::Dereference))
        .count()
}
