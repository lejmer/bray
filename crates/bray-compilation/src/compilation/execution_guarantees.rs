mod anonymous;
mod completion;
mod condition;
mod conformance;
mod declared;
mod failure;
mod imported;

// rust-style: allow(separate-test-module, reason = "the tests compile whole programs to check that joined outcomes keep their facts, so they cover the declared, joined and queried guarantees together")
#[cfg(test)]
mod outcome_tests;
mod predicate;
mod projection;
mod query;
mod scan;

pub(in crate::compilation) use condition::selected_predicates;

pub(in crate::compilation) use anonymous::local_unit_inputs;
pub(in crate::compilation) use conformance::ContractComparison;
pub(in crate::compilation) use failure::{guarantee_diagnostic, hinted_guarantee_diagnostic};
