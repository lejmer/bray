use super::InterfaceIds;

/// One artifact-stable generic argument.
pub type InterfaceGenericArgument = bray_symbols::GenericArgument<InterfaceIds>;

/// One artifact-stable generic substitution.
pub type InterfaceGenericSubstitution = bray_symbols::GenericSubstitutionData<InterfaceIds>;

/// One applied trait using artifact-local semantic references.
pub type InterfaceTraitApplication = bray_symbols::TraitApplicationData<InterfaceIds>;

/// One selected implementation witness using artifact-local semantic references.
pub type InterfaceImplementationInstance = bray_symbols::ImplementationInstanceData<InterfaceIds>;

/// One substituted callable definition using artifact-local semantic references.
pub type InterfaceCallableInstance = bray_symbols::CallableInstanceData<InterfaceIds>;

/// One selected static reference using artifact-local semantic references.
pub type InterfaceStaticReference = bray_symbols::StaticReferenceSelection<InterfaceIds>;
