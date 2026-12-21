use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue, DiagnosticType};

/// A target dependency that a checked declaration contract or result relied on.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTargetDependency {
    /// A compiler-known target property, named by its source path such as `target.identity.SYSTEM`.
    Property(crate::DiagnosticName),
    /// One layout measure of a type.
    Layout {
        /// The measured type.
        ty: DiagnosticType,
        /// The measure that was read.
        measure: DiagnosticLayoutMeasure,
    },
}

/// One target-dependent layout measure of a type.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticLayoutMeasure {
    /// Byte size.
    Size,
    /// Byte alignment.
    Alignment,
    /// Byte offset of the trailing storage.
    TrailingOffset,
    /// Byte stride of the trailing storage's elements.
    TrailingStride,
}

impl DiagnosticLayoutMeasure {
    /// Returns the stable machine key for this measure.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Alignment => "alignment",
            Self::TrailingOffset => "trailing_offset",
            Self::TrailingStride => "trailing_stride",
        }
    }
}

/// The value of one target dependency.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTargetValue {
    /// A string constant property value without source escaping applied.
    String(crate::DiagnosticSnippet),
    /// An unsigned integer property value or layout measure.
    Integer(u64),
    /// A Boolean property value.
    Boolean(bool),
}

impl DiagnosticArg {
    /// Creates the target dependency that a checked result relied on.
    pub const fn target_dependency(dependency: DiagnosticTargetDependency) -> Self {
        Self::new(
            DiagnosticArgName::TargetDependency,
            DiagnosticArgValue::TargetDependency(dependency),
        )
    }

    /// Creates the target dependency value that a dependency interface recorded.
    pub const fn expected_target_value(value: DiagnosticTargetValue) -> Self {
        Self::new(DiagnosticArgName::ExpectedTargetValue, DiagnosticArgValue::TargetValue(value))
    }

    /// Creates the target dependency value on the target being compiled for.
    pub const fn actual_target_value(value: DiagnosticTargetValue) -> Self {
        Self::new(DiagnosticArgName::ActualTargetValue, DiagnosticArgValue::TargetValue(value))
    }
}
