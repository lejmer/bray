use bray_ir::{MirPlace, MirProjectionKind, MirStorageId, MirStorageKind, MirUnit};
use bray_symbols::{BorrowKind, SemanticValueStore, TypeData};

use super::super::dense::{DenseIndex, DenseSet};
use super::declared::BorrowRules;
use super::model::{Loan, LoanId, LoanOrigin};
use super::places::Loans;
use super::rows::{PlaceRows, Rows};

impl Rows {
    /// Adds a loan for what each part of a static leads to, for the parts that the body names and for the rest. Returns
    /// the rows of the parts with their loans.
    pub(super) fn static_loans(
        &self,
        unit: &MirUnit,
        values: &SemanticValueStore,
        rules: &BorrowRules<'_>,
        loans: &mut Vec<Loan>,
    ) -> Box<[(PlaceRows, LoanId)]> {
        let mut found = Vec::new();

        for (storage, data) in unit.storages_with_ids() {
            let (Some(_), Some(row)) = (data.kind().static_declaration(), self.storage(storage)) else {
                continue;
            };

            let mut parts = Vec::new();

            self.add_smallest_parts(row, &mut Vec::new(), &mut Vec::new(), &mut parts);

            for (rows, path, ty) in parts {
                let part = MirPlace::new(storage, path, ty);

                let place = match values.type_data(ty) {
                    TypeData::Borrow { target, .. } => part.project(MirProjectionKind::Dereference, *target),
                    _ => part,
                };

                found.push((rows, LoanId::from_index(loans.len())));

                loans.push(Loan {
                    origin: LoanOrigin::Static,
                    kind: BorrowKind::Shared,
                    carries_borrows: (rules.carries_borrows)(place.ty()),
                    takes_named: (rules.names_borrows)(place.ty()),
                    place,
                });
            }
        }

        found.into_boxed_slice()
    }
}

impl Loans<'_> {
    /// Returns these loans for an analysis in which each part of an owned input that the body names, and the rest of its
    /// parts, have loans of their own for the borrows that came in with them. That tells apart what two parts of one
    /// input lead to.
    pub(in crate::body) fn with_separate_inputs(&self) -> Self {
        let mut loans = self.loans.to_vec();
        let mut separate = Vec::new();

        for (storage, contents, _) in &self.inputs {
            let whole = self.loan(*contents);

            // Nobody sees what a destructor does with the parts of its value, so they stay together.
            let is_kept_by_caller = self
                .unit
                .storage(*storage)
                .is_some_and(|data| matches!(data.kind(), MirStorageKind::BorrowedParameter(_)));

            if is_kept_by_caller || !matches!(whole.origin(), LoanOrigin::Contents(_)) {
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
