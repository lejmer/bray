mod scope;
mod shape;

pub(crate) use scope::StorageCleanupRequirements;
pub use scope::plan_storage_cleanup;
pub(crate) use shape::{CleanupShape, CleanupShapeResolver};
