mod configuration;
mod contract;
mod wire;

// rust-style: allow(separate-test-module, reason = "the tests round-trip identities through the configuration, contract and wire codecs together")
#[cfg(test)]
mod tests;

pub(in crate::implementation) use configuration::{configuration_identity, runtime_requirements_identity};
pub(super) use contract::{
    decode_identity, decode_specialization_key, encode_identity, encode_specialization_key, specialization_key_identity,
};
pub(crate) use wire::missing;
