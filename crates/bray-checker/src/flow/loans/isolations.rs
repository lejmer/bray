//! The `isolated(...)` postconditions of a body's declaration, as its loans see them.

use bray_ir::{MirStorageId, MirStorageKind};

use super::declared::InputBorrows;
use super::model::{LoanId, LoanOrigin};
use super::places::Loans;

impl Loans<'_> {
    /// Returns the `isolated(...)` postconditions of the body's declaration for inputs that the body has storage for, as
    /// the input that nothing may point into, its storage, and the storage of the other input that it is isolated from or
    /// none for what lies outside the program.
    pub(in crate::flow) fn isolations(&self) -> Vec<(u32, MirStorageId, Option<MirStorageId>)> {
        let Some(declared) = self.rules.body else {
            return Vec::new();
        };

        let input = |position| {
            self.unit.storages_with_ids().find_map(|(id, storage)| {
                matches!(
                    *storage.kind(),
                    MirStorageKind::Parameter(at) | MirStorageKind::BorrowedParameter(at) if at == position
                )
                .then_some(id)
            })
        };

        declared
            .isolated
            .iter()
            .filter_map(|isolation| {
                let storage = isolation.storage.position;

                let from = match isolation.from.as_ref().map(|from| from.position) {
                    Some(from) if from == storage => return None,
                    Some(from) => Some(input(from)?),
                    None => None,
                };

                Some((storage, input(storage)?, from))
            })
            .collect()
    }

    /// Returns whether a loan points into the storage of the input at a position, whose storage in the body is
    /// `storage`: the borrow that the call lends through it, the borrows that a raw pointer in an owned input brings, or
    /// a borrow that the body makes of it.
    pub(in crate::flow) fn points_into_input(&self, loan: LoanId, position: u32, storage: MirStorageId) -> bool {
        let loan = self.loan(loan);

        let lent = self
            .rules
            .body
            .is_some_and(|body| matches!(body.input(position), InputBorrows::Lent { .. }));

        match loan.origin() {
            LoanOrigin::Lent(at) => at == position,
            // What is stored where a raw pointer points doesn't point there itself.
            LoanOrigin::Contents(at) => at == position && !lent && !self.is_raw_pointer(loan.place().ty()),
            LoanOrigin::Pointer(at) => at == position,
            LoanOrigin::Borrow(_) | LoanOrigin::Default(_) => loan.place().storage() == storage,
            LoanOrigin::Static | LoanOrigin::Outside { .. } => false,
        }
    }
}
