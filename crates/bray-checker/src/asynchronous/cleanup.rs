mod scope;
mod shape;

pub use scope::plan_storage_cleanup;
pub(crate) use scope::{GraphCleanup, StorageCleanupRequirements};
pub(crate) use shape::{CleanupShape, CleanupShapeResolver};
