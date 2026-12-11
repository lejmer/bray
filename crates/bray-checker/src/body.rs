//! The check of one MIR body against its declaration.
//!
//! Each body computes its shared facts once, and its flow-sensitive analyses run on one forward dataflow framework.

mod cleanup;
mod dataflow;
mod dense;
mod facts;
mod initialization;
#[cfg(test)]
mod test_support;

pub use cleanup::{PathCleanup, ValueEnd};
pub use dataflow::{BodyLocation, ForwardAnalysis, ForwardResults, solve_forward};
pub use dense::{DenseIndex, DenseSet};
pub use facts::{BodyFacts, MovePathId, MovePaths};
pub use initialization::{InitializationAnalysis, InitializationState, InitializationStatus};
