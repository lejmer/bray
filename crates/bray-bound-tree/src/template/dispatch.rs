use bray_symbols::{AnySymbolId, SemanticIds, SemanticValue, SymbolIds};

/// The exact checked witness source selected for a callable operation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateDispatch<I: SemanticIds = SymbolIds> {
    /// A concrete implementation and its checked generic application.
    #[semantic(tag = 1)]
    Implementation(I::Symbol<AnySymbolId>, I::Substitution),
    /// The implementation that the generic arguments select for a type and a trait.
    #[semantic(tag = 2)]
    Requirement(I::ImplementationRequirement),
}

impl CheckedTemplateDispatch {
    /// Returns the type and the trait whose implementation the generic arguments select.
    pub const fn requirement(&self) -> Option<bray_symbols::ImplementationRequirementKey> {
        match self {
            Self::Implementation(..) => None,
            Self::Requirement(requirement) => Some(*requirement),
        }
    }
}
