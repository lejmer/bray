use super::InterfaceIds;

/// A portable storage effect.
pub type InterfaceStorageEffect = bray_symbols::StorageEffect<InterfaceIds>;

/// A portable normal outcome.
pub type InterfaceNormalOutcome = bray_symbols::NormalOutcome<InterfaceIds>;

/// A portable abnormal outcome.
pub type InterfaceFailureOutcome = bray_symbols::FailureOutcome<InterfaceIds>;

/// A portable dependency contract.
pub type InterfaceDependencyContract = bray_symbols::DependencyContractTemplateData<InterfaceIds>;
