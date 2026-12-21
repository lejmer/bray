//! Conditions as constant terms, which packages exchange.

mod decode;
mod encode;

// rust-style: allow(separate-test-module, reason = "the tests round-trip conditions through both encode and decode")
#[cfg(test)]
mod tests;

pub(crate) use decode::{
    OwnerInputs, TrustedArguments, decode, decode_body_facts, decode_completion, decode_references, decode_trusted,
};
pub use decode::{execution_condition_from_term, execution_condition_from_type_term};
pub use encode::execution_condition_term;
pub(crate) use encode::{ConditionEncoder, before_call};
