mod binding;
mod cycle;
mod semantic_value;
mod symbol_graph;

// rust-style: allow(separate-test-module, reason = "the tests cover the binding and symbol graph diagnostics together")
#[cfg(test)]
mod tests;

pub(crate) use binding::diagnostic_binding_failure;

pub(crate) use cycle::diagnostic_cycle_failure;
pub use semantic_value::diagnostic_semantic_value_failure;
pub(crate) use symbol_graph::diagnostic_symbol_capacity_failure;

pub(super) use super::FactCycle;
pub(super) use super::diagnostic_context;
pub(super) use super::runtime_diagnostic;
