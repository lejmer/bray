use super::InterfaceIds;

/// Durable closed constant value representation.
pub type InterfaceConstantValue = bray_symbols::ConstantValueData<InterfaceIds>;

/// Durable payload of one closed constant value.
pub type InterfaceConstantValueKind = bray_symbols::ConstantValueKind<InterfaceIds>;

/// Durable checked open constant term.
pub type InterfaceConstantTerm = bray_symbols::ConstantTermData<InterfaceIds>;

/// Durable constant projection using interface-local semantic references.
pub type InterfaceConstantProjection = bray_symbols::ConstantProjectionKind<
    super::InterfaceConstantTermId,
    crate::InterfaceSymbolReference,
    crate::InterfaceSymbolReference,
>;
