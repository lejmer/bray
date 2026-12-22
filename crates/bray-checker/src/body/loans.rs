mod analysis;
mod declared;
mod handed;
mod held;
mod parts;
mod places;
mod rows;
mod separate;
mod split;
mod state;

pub use analysis::{BodyLoans, LoanAnalysis};
pub use declared::{
    BorrowRules, DeclaredInputs, EndChanges, InputBorrows, InputPart, KeptParts, PlacedPart, SharedChanges,
    StoredBorrows,
};
pub(super) use places::Holder;
pub use places::{Loan, LoanId, LoanOrigin, Loans};
pub use state::LoanState;
pub(super) use state::{before_reference, is_behind_reference, reference_depth};
