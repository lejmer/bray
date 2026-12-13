//! What holds at the points of a body.

mod find;
mod merges;
mod operations;
mod paths;

pub(super) use find::{BodyPremises, KnownFacts};
pub(super) use operations::ContractCall;
