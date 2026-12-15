use crate::InterfaceValidationField;

/// Integer representation that rejected an untrusted value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InterfaceIntegerTarget {
    /// Unsigned 16-bit wire value.
    U16,
    /// Unsigned 32-bit wire value.
    U32,
    /// Unsigned 64-bit wire value.
    U64,
    /// Host-sized allocation or slice value.
    Usize,
}

/// Stable category for invalid UTF-8 supplied by an interface artifact.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InterfaceUtf8Failure {
    /// An invalid byte sequence of the given length was encountered.
    InvalidSequence {
        /// Length of the invalid byte sequence when known.
        error_length: Option<u64>,
    },
    /// The input ended within an otherwise valid UTF-8 sequence.
    IncompleteSequence,
}

/// Exact malformed structural contract retained by interface validation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InterfaceMalformedCause {
    /// A required section is absent from the artifact. The context names the section.
    SectionMissing,
    /// A required value was absent.
    Missing {
        field: InterfaceValidationField,
    },
    /// A required value was absent for one indexed entry.
    MissingAt {
        field: InterfaceValidationField,
        index: u64,
    },
    /// A value failed its domain constructor or shape contract.
    InvalidValue {
        field: InterfaceValidationField,
    },
    /// The value of one indexed entry failed its shape contract.
    InvalidValueAt {
        field: InterfaceValidationField,
        index: u64,
    },
    /// A closed wire discriminant was unknown.
    InvalidDiscriminant {
        field: InterfaceValidationField,
        actual: u64,
    },
    /// A scalar value disagreed with its exact required value.
    ValueMismatch {
        field: InterfaceValidationField,
        expected: u64,
        actual: u64,
    },
    /// A declared count disagreed with the retained values.
    CountMismatch {
        field: InterfaceValidationField,
        expected: u64,
        actual: u64,
    },
    /// A reference addressed a missing table slot.
    InvalidReference {
        field: InterfaceValidationField,
        index: u64,
        available: u64,
    },
    /// A position is not below the number of positions in its sequence.
    PositionPastSequence {
        field: InterfaceValidationField,
        position: u64,
        count: u64,
    },
    /// A reference addressed a slot that its owner did not declare.
    UndeclaredReference {
        field: InterfaceValidationField,
        index: u64,
    },
    /// A value appeared where its container never carries that kind of value.
    Unsupported {
        field: InterfaceValidationField,
    },
    /// Values violated their required strict ordering.
    OrderingViolation {
        field: InterfaceValidationField,
        previous: u64,
        actual: u64,
    },
    /// An entry broke the required strict ordering of a value that has no number.
    OrderingViolationAt {
        field: InterfaceValidationField,
        index: u64,
    },
    /// An entry repeated a unique value that has no number.
    DuplicateAt {
        field: InterfaceValidationField,
        index: u64,
    },
    /// A unique value or slot appeared more than once.
    Duplicate {
        field: InterfaceValidationField,
        index: u64,
    },
    /// A supposedly acyclic record graph contains a cycle.
    Cycle {
        field: InterfaceValidationField,
        index: u64,
    },
    /// A numeric value cannot fit its required representation.
    NumericOverflow {
        field: InterfaceValidationField,
        value: u64,
        target: InterfaceIntegerTarget,
    },
    /// A length or offset is not aligned to its required unit.
    InvalidAlignment {
        field: InterfaceValidationField,
        value: u64,
        alignment: u64,
    },
    /// A byte range overflowed its stable representation.
    RangeOverflow {
        offset: u64,
        length: u64,
    },
    /// Two independently declared byte ranges overlap.
    RangeOverlap {
        offset: u64,
        length: u64,
        conflicting_offset: u64,
        conflicting_length: u64,
    },
    /// A declared length disagreed with the retained value.
    LengthMismatch {
        field: InterfaceValidationField,
        expected: u64,
        actual: u64,
    },
    /// Decoded plain data is not a valid semantic value.
    InvalidSemanticValue {
        field: InterfaceValidationField,
        defect: bray_diagnostics::DiagnosticSemanticValueDefect,
    },
    /// Decoded package-interface contracts broke a semantic rule.
    SemanticRule {
        rule: bray_diagnostics::DiagnosticInterfaceSemanticRule,
        subject: Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject>,
    },
    /// Decoded package-interface declaration records broke a rule.
    DeclarationRule {
        rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule,
        subject: Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject>,
    },
    /// Decoded package-interface checked templates broke a rule.
    TemplateRule {
        rule: bray_diagnostics::DiagnosticInterfaceTemplateRule,
        subject: Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject>,
    },
    /// A target property holds a value of another kind than the property takes.
    TargetPropertyValueKind {
        property: bray_target::TargetPropertyKind,
        expected: bray_diagnostics::DiagnosticTargetPredicateValueKind,
        actual: bray_diagnostics::DiagnosticTargetPredicateValueKind,
    },
    /// A decoded executable template payload broke a rule.
    ExecutableTemplateRule {
        rule: bray_diagnostics::DiagnosticExecutableTemplateRule,
        subject: Option<bray_diagnostics::DiagnosticInterfaceSemanticSubject>,
    },
    /// A decoded executable template body broke a structural rule.
    UnitRule(bray_ir::MirValidationError),
}

impl From<bray_symbols::ModulePathKeyError> for InterfaceMalformedCause {
    fn from(error: bray_symbols::ModulePathKeyError) -> Self {
        let field = InterfaceValidationField::ModulePath;

        match error {
            bray_symbols::ModulePathKeyError::NoSegments => Self::Missing { field },
            bray_symbols::ModulePathKeyError::InvalidSegment { index } => {
                Self::InvalidValueAt { field, index: index as u64 }
            }
        }
    }
}

impl From<bray_symbols::SynthesizedOrdinalError> for InterfaceMalformedCause {
    fn from(error: bray_symbols::SynthesizedOrdinalError) -> Self {
        let rule = match error {
            bray_symbols::SynthesizedOrdinalError::Required => {
                bray_diagnostics::DiagnosticInterfaceDeclarationRule::SynthesizedOrdinalRequired
            }
            bray_symbols::SynthesizedOrdinalError::Forbidden => {
                bray_diagnostics::DiagnosticInterfaceDeclarationRule::SynthesizedOrdinalForbidden
            }
        };

        Self::DeclarationRule { rule, subject: None }
    }
}

impl From<crate::CompilerKnownReferenceError> for InterfaceMalformedCause {
    fn from(error: crate::CompilerKnownReferenceError) -> Self {
        let rule = match error {
            crate::CompilerKnownReferenceError::TooDeep => {
                bray_diagnostics::DiagnosticInterfaceDeclarationRule::CompilerKnownReferenceDepth
            }
            crate::CompilerKnownReferenceError::NotCompilerKnown => {
                bray_diagnostics::DiagnosticInterfaceDeclarationRule::CompilerKnownReferenceRoot
            }
        };

        Self::DeclarationRule { rule, subject: None }
    }
}
