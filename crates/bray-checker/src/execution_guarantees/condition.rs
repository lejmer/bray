mod context;
mod hashing;
mod interning;
mod memo;
mod model;
mod observations;
mod operands;
mod ordering;
mod proof;
mod substitution;
mod tags;
mod traversal;
mod values;

// rust-style: allow(separate-test-module, reason = "the tests cover the condition model, its observations and its storage projections together")
#[cfg(test)]
mod tests;

pub use model::{
    ExecutionCallResult, ExecutionCallee, ExecutionCondition, ExecutionConditionKind, ExecutionDescriptorKind,
    ExecutionObservationKind,
};

pub(crate) use context::ExecutionProof;

pub use operands::ExecutionOperands;
