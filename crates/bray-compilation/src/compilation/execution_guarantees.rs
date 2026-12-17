mod anonymous;
mod completion;
mod condition;
mod conformance;
mod declared;
mod failure;
mod imported;
#[cfg(test)]
mod outcome_tests;
mod predicate;
mod projection;
mod query;
mod scan;

pub(in crate::compilation) use anonymous::local_unit_inputs;
pub(in crate::compilation) use failure::{guarantee_diagnostic, hinted_guarantee_diagnostic};
