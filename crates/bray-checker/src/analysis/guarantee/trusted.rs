mod borrows;
mod captured;
mod carriers;
mod check;
mod cleanup;
mod completion;
mod dependencies;
mod diagnostic;
mod guarantees;
mod observations;
mod owned;
mod proof;
mod returned;
mod transfers;

pub(in crate::analysis) use captured::ExitWrites;
pub(in crate::analysis) use carriers::{
    ReturnedCarrier, portable as portable_term, portable_path as portable_carrier_path,
};
pub(in crate::analysis) use check::{CallAdmissionChecks, TrustedChecks};
pub(in crate::analysis) use owned::{NormalReturn, OwnedReturnCondition};

pub(in crate::analysis::guarantee) use carriers::result_projection as static_carrier;
