use bray_symbols::{BorrowKind, TypeId};

use super::super::dense::DenseSet;
use super::held::{Held, HeldValue};
use super::model::LoanId;
use super::places::Loans;
use super::state::LoanState;

impl LoanState {
    /// Returns the loans that a loan was made through: those that the first reference on the way to its place holds, and
    /// those that they were made through.
    pub(super) fn borrows_around(&self, loans: &Loans<'_>, loan: LoanId) -> DenseSet<LoanId> {
        let mut around = DenseSet::empty(loans.len());
        let mut pending = vec![loan];

        while let Some(loan) = pending.pop() {
            let borrow = loans.loan(loan);

            if !borrow.is_made_by_body() || !borrow.is_behind_reference() {
                continue;
            }

            for loan in self.borrowed(loans, loan).own.iter() {
                if !around.contains(loan) {
                    around.insert(loan);
                    pending.push(loan);
                }
            }
        }

        around
    }

    /// Returns the loans in `value`, what a value of type `ty` holds, of which the value or what it leads to may hold more
    /// than one borrow.
    ///
    /// The body makes only one mutable borrow with each loan, and the caller tells the borrows apart that come in with one
    /// input, so those count only when they were split. A shared borrow of the body can always be copied, and a shared
    /// borrow of a part of what it borrows belongs to the same loan.
    pub(super) fn several(&self, loans: &Loans<'_>, ty: TypeId, value: HeldValue) -> DenseSet<LoanId> {
        let mut found = DenseSet::empty(loans.len());
        let mut behind = DenseSet::empty(loans.len());
        let mut once = DenseSet::empty(loans.len());
        let mut pending = vec![(ty, value)];

        let may_be_several = |loan| {
            let borrow = loans.loan(loan);

            self.split.contains(loan) || borrow.is_made_by_body() && borrow.kind() == BorrowKind::Shared
        };

        while let Some((ty, value)) = pending.pop() {
            let holds_several = (loans.rules.holds_several)(ty);

            found.union_with(&value.repeated(loans));

            let held = value.flat();

            behind.union_with(&held.inside);

            for loan in held.own.iter() {
                if (holds_several || once.contains(loan)) && may_be_several(loan) {
                    found.insert(loan);
                }

                if once.contains(loan) {
                    continue;
                }

                once.insert(loan);

                let Some(place) = loans.reached_rows(loan) else {
                    continue;
                };

                let borrow = loans.loan(loan);
                let around = self.at(loans, place);

                // The storage of an input is only where its loans came in.
                if borrow.is_made_by_body() && !borrow.is_behind_reference() {
                    pending.push((borrow.place().ty(), around));
                } else {
                    behind.union_with(&around.flat().inside);
                }
            }
        }

        for loan in behind.iter().filter(|loan| may_be_several(*loan)) {
            found.insert(loan);
        }

        found
    }

    /// Records the loans that a value holds in its other parts already when the body writes `written` into one of them.
    pub(super) fn note_repeated(&mut self, others: &Held, written: &Held) {
        for loan in written.own.iter().filter(|loan| others.own.contains(*loan)) {
            self.split.insert(loan);
        }
    }

    /// Records the loans in `written` of which the storage that the body writes it to already led to a borrow, as `inside`
    /// says. `reached` are the loans of that storage.
    ///
    /// The caller sees which borrows it lends through one input, so those don't count within what the same input leads to.
    pub(super) fn note_second_borrows(
        &mut self,
        loans: &Loans<'_>,
        reached: &DenseSet<LoanId>,
        inside: &DenseSet<LoanId>,
        written: &Held,
    ) {
        for loan in written.own.iter().filter(|loan| inside.contains(*loan)) {
            let borrow = loans.loan(loan);

            let is_from_same_input = !borrow.is_made_by_body()
                && reached.iter().any(|reached| {
                    let mut around = self.borrows_around(loans, reached);

                    around.insert(reached);

                    around
                        .iter()
                        .map(|around| loans.loan(around))
                        .any(|around| !around.is_made_by_body() && around.place().storage() == borrow.place().storage())
                });

            if !is_from_same_input {
                self.split.insert(loan);
            }
        }
    }
}
