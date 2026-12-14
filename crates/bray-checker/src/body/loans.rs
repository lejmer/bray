mod analysis;
mod declared;
mod places;
mod state;

pub use analysis::{BodyLoans, LoanAnalysis};
pub use declared::{BorrowRules, DeclaredInputs, EndChanges, InputBorrows};
pub(super) use places::Holder;
pub use places::{Loan, LoanId, LoanOrigin, Loans};
pub use state::LoanState;
pub(super) use state::{is_behind_reference, reference_depth};
