use bray_symbols_derive::SemanticValue;

/// An independent property of ordinary callable execution.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ExecutionProperty {
    /// Execution has no runtime effects, including cleanup effects.
    #[semantic(tag = 1)]
    Pure,
    /// Execution and cleanup terminate normally on valid inputs.
    #[semantic(tag = 2)]
    Total,
}

impl ExecutionProperty {
    /// Every execution property.
    pub const ALL: [Self; 2] = [Self::Pure, Self::Total];

    /// Resolves a language execution property name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "pure" => Some(Self::Pure),
            "total" => Some(Self::Total),
            _ => None,
        }
    }

    /// Returns the property's source spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pure => "pure",
            Self::Total => "total",
        }
    }
}
