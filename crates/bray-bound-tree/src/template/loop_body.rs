use bray_symbols::SemanticValue;

use super::CheckedTemplateNodeId;

/// The completion protocol of one checked loop kernel.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateLoopBody {
    /// A normal body completes this iteration and repeats the condition.
    #[semantic(tag = 1)]
    Repeat(CheckedTemplateNodeId),
    /// A nullable body result finishes the loop when present and otherwise repeats.
    #[semantic(tag = 2)]
    Return(CheckedTemplateNodeId),
}

impl CheckedTemplateLoopBody {
    /// Returns the body expression retaining its completion protocol.
    pub const fn node(self) -> CheckedTemplateNodeId {
        match self {
            Self::Repeat(node) | Self::Return(node) => node,
        }
    }

    pub(super) fn map(self, map: &mut impl FnMut(CheckedTemplateNodeId) -> CheckedTemplateNodeId) -> Self {
        match self {
            Self::Repeat(node) => Self::Repeat(map(node)),
            Self::Return(node) => Self::Return(map(node)),
        }
    }
}
