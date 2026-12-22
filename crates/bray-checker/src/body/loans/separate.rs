use bray_ir::{MirPlace, MirStorageId};

use super::super::dense::{DenseIndex, DenseSet};
use super::places::{LoanId, LoanOrigin, Loans};
use super::rows::PlaceRows;

impl Loans<'_> {
    /// Returns these loans for an analysis in which each part of an owned input that the body names, and the rest of its
    /// parts, have loans of their own for the borrows that came in with them. That tells apart what two parts of one
    /// input lead to.
    pub(in crate::body) fn with_separate_inputs(&self) -> Self {
        let mut loans = self.loans.to_vec();
        let mut separate = Vec::new();

        for (storage, contents, _) in &self.inputs {
            let whole = self.loan(*contents);

            if !matches!(whole.origin(), LoanOrigin::Contents(_)) {
                continue;
            }

            let row = self.rows.storage(*storage).expect("an input that brings borrows has a row");
            let mut parts = Vec::new();

            self.rows.add_smallest_parts(row, &mut Vec::new(), &mut Vec::new(), &mut parts);

            for (rows, path, ty) in parts {
                let mut loan = whole.clone();

                loan.place = MirPlace::new(*storage, path, ty);
                loans.push(loan);
                separate.push(rows);
            }
        }

        let mut came_in = DenseSet::empty(loans.len());
        let mut vouched = DenseSet::empty(loans.len());

        self.came_in.iter().for_each(|loan| came_in.insert(loan));
        self.vouched.iter().for_each(|loan| vouched.insert(loan));

        (self.len()..loans.len()).for_each(|loan| came_in.insert(LoanId::from_index(loan)));

        let mut separated = self.clone();

        separated.loans = loans.into_boxed_slice();
        separated.came_in = came_in;
        separated.vouched = vouched;
        separated.separate = separate.into_boxed_slice();

        separated
    }

    /// Returns the rows of each part of an owned input that has a loan of its own, with that loan.
    pub(super) fn separate_parts(&self) -> impl Iterator<Item = (&PlaceRows, LoanId)> {
        let first = self.len() - self.separate.len();

        self.separate.iter().zip((first..).map(LoanId::from_index))
    }

    /// Returns the loan of the whole input for one of a separate part, and any other loan as it is.
    pub(in crate::body) fn whole_input(&self, loan: LoanId) -> LoanId {
        if loan.index() < self.len() - self.separate.len() {
            return loan;
        }

        let part = self.loan(loan).place().storage();

        self.inputs
            .iter()
            .find_map(|(input, own, _)| (*input == part).then_some(*own))
            .expect("a separate part belongs to an input")
    }

    /// Returns whether the parts of an input have loans of their own.
    pub(super) fn is_separate(&self, input: MirStorageId) -> bool {
        self.separate_parts()
            .any(|(_, loan)| self.loan(loan).place().storage() == input)
    }
}
