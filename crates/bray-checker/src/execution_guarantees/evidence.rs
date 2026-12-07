mod call;
mod join;
mod model;

pub(crate) use model::{ArgumentRegions, ExecutionFailureRow, MemoryAccessProof};
pub use model::{ExecutionCallEvidence, UnprovenExecutionCondition};
