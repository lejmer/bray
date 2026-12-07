mod address;
mod binding;

pub use address::{StorageAddressValue, StorageMutationTarget, StorageTargetRetirement, StorageValueRetirement};
pub use binding::{ReportDependencies, StorageDependencyCompleteness, StorageValueBinding};
