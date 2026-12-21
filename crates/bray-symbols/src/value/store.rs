mod concrete;
mod core;
mod table;

// rust-style: allow(separate-test-module, reason = "the file validates values against the store tables, test only, and its tests cover the tables and values together")
#[cfg(test)]
mod validation;

pub use core::SemanticValueStore;
