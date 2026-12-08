use crate::DiagnosticSnippet;

/// One literal argument of a compiler-provided target-control operation, named as the declaration names it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTargetControlParameter {
    Feature,
    Template,
    Constraints,
    Clobbers,
    Features,
    Options,
}

impl DiagnosticTargetControlParameter {
    /// Returns the parameter name that the compiler-provided declaration spells.
    pub const fn source_name(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Template => "template",
            Self::Constraints => "constraints",
            Self::Clobbers => "clobbers",
            Self::Features => "features",
            Self::Options => "options",
        }
    }
}

/// One tuple type argument of an inline-assembly operation, named as the declaration names it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInlineAssemblyGroup {
    Inputs,
    Outputs,
    Labels,
}

impl DiagnosticInlineAssemblyGroup {
    /// Returns the type parameter name that the compiler-provided declaration spells.
    pub const fn source_name(self) -> &'static str {
        match self {
            Self::Inputs => "Inputs",
            Self::Outputs => "Outputs",
            Self::Labels => "Labels",
        }
    }
}

/// The exact target-independent rule that a target-control operation in source breaks.
///
/// Snippets hold the source text of the offending constraint, placeholder, clobber or feature.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTargetControlProblem {
    NotLiteral {
        parameter: DiagnosticTargetControlParameter,
    },
    RelaxedFence,
    FenceOrderNotWrittenInPlace,
    UnknownOptionBits {
        bits: u64,
    },
    UnwindOption,
    PureDivergingAssembly,
    PureMemoryClobber {
        clobber: DiagnosticSnippet,
    },
    EmptyClobberAbi {
        clobber: DiagnosticSnippet,
    },
    EmptyListEntry {
        list: DiagnosticTargetControlParameter,
    },
    TooManyOperands {
        count: u64,
        maximum: u64,
    },
    ConstraintListTooLong {
        length: u64,
        maximum: u64,
    },
    ConstraintMissingClass {
        constraint: DiagnosticSnippet,
    },
    ConstraintModifierInClass {
        constraint: DiagnosticSnippet,
    },
    ConstraintNul {
        constraint: DiagnosticSnippet,
    },
    ConstraintUnclosedRegister {
        constraint: DiagnosticSnippet,
    },
    ConstraintUnopenedRegister {
        constraint: DiagnosticSnippet,
    },
    ConstraintEmptyRegister {
        constraint: DiagnosticSnippet,
    },
    ConstraintBraceInClass {
        constraint: DiagnosticSnippet,
    },
    ConstraintReservedClassOutput {
        constraint: DiagnosticSnippet,
    },
    GroupNotTuple {
        group: DiagnosticInlineAssemblyGroup,
    },
    ConstraintWithoutElement {
        constraint: DiagnosticSnippet,
        group: DiagnosticInlineAssemblyGroup,
    },
    ElementsWithoutConstraint {
        group: DiagnosticInlineAssemblyGroup,
        elements: u64,
        constraints: u64,
    },
    InOutTypeMismatch {
        constraint: DiagnosticSnippet,
    },
    OutputAfterNonOutput {
        constraint: DiagnosticSnippet,
    },
    InputsNotWrittenInPlace {
        constraint: DiagnosticSnippet,
    },
    ImmediateNotLiteral {
        constraint: DiagnosticSnippet,
    },
    ImmediateNotInteger {
        constraint: DiagnosticSnippet,
    },
    ImmediateTooLarge {
        constraint: DiagnosticSnippet,
    },
    SymbolNotCallable {
        constraint: DiagnosticSnippet,
    },
    SymbolNotName {
        constraint: DiagnosticSnippet,
    },
    SymbolNotDeclaration {
        constraint: DiagnosticSnippet,
    },
    SymbolNotCallableDeclaration {
        constraint: DiagnosticSnippet,
    },
    MemoryNotPointer {
        constraint: DiagnosticSnippet,
    },
    LabelNotCallable {
        constraint: DiagnosticSnippet,
    },
    LabelHasParameters {
        constraint: DiagnosticSnippet,
    },
    LabelNotSynchronous {
        constraint: DiagnosticSnippet,
    },
    LabelReturns {
        constraint: DiagnosticSnippet,
    },
    RegisterTypeNoRepresentation {
        constraint: DiagnosticSnippet,
    },
    RegisterTypeNotScalar {
        constraint: DiagnosticSnippet,
    },
    RegisterIntegerInFloatingClass {
        constraint: DiagnosticSnippet,
    },
    RegisterPointerInFloatingClass {
        constraint: DiagnosticSnippet,
    },
    RegisterFloatingInIntegerClass {
        constraint: DiagnosticSnippet,
    },
    RegisterTooWide {
        constraint: DiagnosticSnippet,
        width: u64,
        limit: u64,
    },
    TemplateNul,
    TemplatePlaceholderNumber {
        placeholder: DiagnosticSnippet,
    },
    TemplatePlaceholderUnclosed {
        placeholder: DiagnosticSnippet,
    },
    TemplateOperand {
        placeholder: DiagnosticSnippet,
        count: u64,
    },
    FeatureNameCharacter {
        feature: DiagnosticSnippet,
    },
}

impl DiagnosticTargetControlProblem {
    /// Returns the stable machine key for this problem.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NotLiteral { .. } => "not_literal",
            Self::RelaxedFence => "relaxed_fence",
            Self::FenceOrderNotWrittenInPlace => "fence_order_not_written_in_place",
            Self::UnknownOptionBits { .. } => "unknown_option_bits",
            Self::UnwindOption => "unwind_option",
            Self::PureDivergingAssembly => "pure_diverging_assembly",
            Self::PureMemoryClobber { .. } => "pure_memory_clobber",
            Self::EmptyClobberAbi { .. } => "empty_clobber_abi",
            Self::EmptyListEntry { .. } => "empty_list_entry",
            Self::TooManyOperands { .. } => "too_many_operands",
            Self::ConstraintListTooLong { .. } => "constraint_list_too_long",
            Self::ConstraintMissingClass { .. } => "constraint_missing_class",
            Self::ConstraintModifierInClass { .. } => "constraint_modifier_in_class",
            Self::ConstraintNul { .. } => "constraint_nul",
            Self::ConstraintUnclosedRegister { .. } => "constraint_unclosed_register",
            Self::ConstraintUnopenedRegister { .. } => "constraint_unopened_register",
            Self::ConstraintEmptyRegister { .. } => "constraint_empty_register",
            Self::ConstraintBraceInClass { .. } => "constraint_brace_in_class",
            Self::ConstraintReservedClassOutput { .. } => "constraint_reserved_class_output",
            Self::GroupNotTuple { .. } => "group_not_tuple",
            Self::ConstraintWithoutElement { .. } => "constraint_without_element",
            Self::ElementsWithoutConstraint { .. } => "elements_without_constraint",
            Self::InOutTypeMismatch { .. } => "in_out_type_mismatch",
            Self::OutputAfterNonOutput { .. } => "output_after_non_output",
            Self::InputsNotWrittenInPlace { .. } => "inputs_not_written_in_place",
            Self::ImmediateNotLiteral { .. } => "immediate_not_literal",
            Self::ImmediateNotInteger { .. } => "immediate_not_integer",
            Self::ImmediateTooLarge { .. } => "immediate_too_large",
            Self::SymbolNotCallable { .. } => "symbol_not_callable",
            Self::SymbolNotName { .. } => "symbol_not_name",
            Self::SymbolNotDeclaration { .. } => "symbol_not_declaration",
            Self::SymbolNotCallableDeclaration { .. } => "symbol_not_callable_declaration",
            Self::MemoryNotPointer { .. } => "memory_not_pointer",
            Self::LabelNotCallable { .. } => "label_not_callable",
            Self::LabelHasParameters { .. } => "label_has_parameters",
            Self::LabelNotSynchronous { .. } => "label_not_synchronous",
            Self::LabelReturns { .. } => "label_returns",
            Self::RegisterTypeNoRepresentation { .. } => "register_type_no_representation",
            Self::RegisterTypeNotScalar { .. } => "register_type_not_scalar",
            Self::RegisterIntegerInFloatingClass { .. } => "register_integer_in_floating_class",
            Self::RegisterPointerInFloatingClass { .. } => "register_pointer_in_floating_class",
            Self::RegisterFloatingInIntegerClass { .. } => "register_floating_in_integer_class",
            Self::RegisterTooWide { .. } => "register_too_wide",
            Self::TemplateNul => "template_nul",
            Self::TemplatePlaceholderNumber { .. } => "template_placeholder_number",
            Self::TemplatePlaceholderUnclosed { .. } => "template_placeholder_unclosed",
            Self::TemplateOperand { .. } => "template_operand",
            Self::FeatureNameCharacter { .. } => "feature_name_character",
        }
    }
}

/// One target-control facility that a target-control operation in source requires from the selected target.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTargetControlRequirement {
    RegisterClass {
        class: DiagnosticSnippet,
    },
    PhysicalRegister {
        register: DiagnosticSnippet,
    },
    Clobber {
        clobber: DiagnosticSnippet,
    },
    ClobberAbi {
        abi: DiagnosticSnippet,
    },
    Feature {
        feature: DiagnosticSnippet,
    },
    IntelDialect,
}

impl DiagnosticTargetControlRequirement {
    /// Returns the stable machine key for this requirement.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::RegisterClass { .. } => "register_class",
            Self::PhysicalRegister { .. } => "physical_register",
            Self::Clobber { .. } => "clobber",
            Self::ClobberAbi { .. } => "clobber_abi",
            Self::Feature { .. } => "feature",
            Self::IntelDialect => "intel_dialect",
        }
    }
}
