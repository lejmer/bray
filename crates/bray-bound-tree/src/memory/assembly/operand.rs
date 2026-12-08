use bray_symbols::{CallableAbi, CallableInstanceData, ConstantValueId, TypeId};

/// Semantic role of one exactly checked inline-assembly operand.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InlineAssemblyOperandKind {
    /// A register-class or explicit-register input.
    Input,
    /// An output that may overlap an unrelated input.
    LateOutput,
    /// An early-clobber output.
    Output,
    /// A tied input and late output.
    InOut,
    /// A tied input and early-clobber output.
    EarlyInOut,
    /// A compile-time integer immediate.
    Immediate,
    /// A closed callable symbol address.
    Symbol,
    /// A pointer naming an addressable memory operand.
    Memory,
    /// A typed alternate control-flow destination.
    Label,
}

/// Why one assembly constraint is not structurally valid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InlineAssemblyConstraintError {
    /// The constraint has a modifier but no register class after it, such as `=`.
    MissingClass,
    /// The register class starts with a modifier character, such as `&reg` or `==reg`.
    ModifierInClass,
    /// The constraint contains a NUL character.
    Nul,
    /// An explicit register opens with `{` without a closing `}`.
    UnclosedRegister,
    /// An explicit register closes with `}` without an opening `{`.
    UnopenedRegister,
    /// The braces of an explicit register are empty.
    EmptyRegister,
    /// A register class or explicit register name contains a brace.
    BraceInClass,
    /// An output constraint names a reserved class such as `m`, `i`, `s` or `label`.
    ReservedClassOutput,
}

/// One structurally parsed assembly constraint with its exact operand role.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InlineAssemblyConstraint<'constraint> {
    kind: InlineAssemblyOperandKind,
    class: &'constraint str,
    explicit: bool,
}

impl<'constraint> InlineAssemblyConstraint<'constraint> {
    /// Parses one complete structural constraint independently of target availability.
    pub fn try_parse(constraint: &'constraint str) -> Result<Self, InlineAssemblyConstraintError> {
        let (kind, class) = if constraint == "label" {
            (InlineAssemblyOperandKind::Label, constraint)
        } else if let Some(class) = constraint.strip_prefix("+&") {
            (InlineAssemblyOperandKind::EarlyInOut, class)
        } else if let Some(class) = constraint.strip_prefix('+') {
            (InlineAssemblyOperandKind::InOut, class)
        } else if let Some(class) = constraint.strip_prefix("=&") {
            (InlineAssemblyOperandKind::Output, class)
        } else if let Some(class) = constraint.strip_prefix('=') {
            (InlineAssemblyOperandKind::LateOutput, class)
        } else if constraint == "i" {
            (InlineAssemblyOperandKind::Immediate, constraint)
        } else if constraint == "s" {
            (InlineAssemblyOperandKind::Symbol, constraint)
        } else if constraint == "m" {
            (InlineAssemblyOperandKind::Memory, constraint)
        } else {
            (InlineAssemblyOperandKind::Input, constraint)
        };

        if kind == InlineAssemblyOperandKind::Label {
            return Ok(Self { kind, class, explicit: false });
        }

        if class.is_empty() {
            return Err(InlineAssemblyConstraintError::MissingClass);
        }

        if class.starts_with(['=', '+', '&', '*', '%']) {
            return Err(InlineAssemblyConstraintError::ModifierInClass);
        }

        if class.contains('\0') {
            return Err(InlineAssemblyConstraintError::Nul);
        }

        let explicit = class.starts_with('{') || class.ends_with('}');

        let class = if explicit {
            class
                .strip_prefix('{')
                .ok_or(InlineAssemblyConstraintError::UnopenedRegister)?
                .strip_suffix('}')
                .ok_or(InlineAssemblyConstraintError::UnclosedRegister)?
        } else {
            class
        };

        if class.is_empty() {
            return Err(InlineAssemblyConstraintError::EmptyRegister);
        }

        if class.contains(['{', '}']) {
            return Err(InlineAssemblyConstraintError::BraceInClass);
        }

        if matches!(
            kind,
            InlineAssemblyOperandKind::Input
                | InlineAssemblyOperandKind::Output
                | InlineAssemblyOperandKind::LateOutput
                | InlineAssemblyOperandKind::InOut
                | InlineAssemblyOperandKind::EarlyInOut
        ) && !explicit
            && matches!(class, "m" | "i" | "s" | "label")
        {
            return Err(InlineAssemblyConstraintError::ReservedClassOutput);
        }

        Ok(Self { kind, class, explicit })
    }

    /// Returns the exact operand role encoded by the constraint.
    pub const fn kind(self) -> InlineAssemblyOperandKind {
        self.kind
    }

    /// Returns the normalized register or reserved constraint class.
    pub const fn class(self) -> &'constraint str {
        self.class
    }

    /// Returns whether the class names one exact physical register.
    pub const fn explicit(self) -> bool {
        self.explicit
    }
}

/// One exact callable symbol retained for assembly relocation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InlineAssemblySymbol {
    instance: CallableInstanceData,
    abi: CallableAbi,
}

impl InlineAssemblySymbol {
    /// Creates a closed callable symbol identity with its checked calling convention.
    pub const fn new(instance: CallableInstanceData, abi: CallableAbi) -> Self {
        Self { instance, abi }
    }

    /// Returns the fully substituted callable instance.
    pub const fn instance(self) -> CallableInstanceData {
        self.instance
    }

    /// Returns the callable calling convention.
    pub const fn abi(self) -> CallableAbi {
        self.abi
    }
}

/// One typed operand descriptor retained after exact target checking.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InlineAssemblyOperand {
    kind: InlineAssemblyOperandKind,
    ty: TypeId,
    input: Option<u16>,
    runtime_input: Option<u16>,
    output: Option<u16>,
    constant: Option<ConstantValueId>,
    symbol: Option<InlineAssemblySymbol>,
    constraint_start: u16,
    constraint_length: u16,
}

impl InlineAssemblyOperand {
    /// Creates one descriptor from its checked structural positions and constraint spelling.
    #[expect(
        clippy::too_many_arguments,
        reason = "the const constructor fills all nine descriptor fields, and the table try_new validates them"
    )]
    pub const fn new(
        kind: InlineAssemblyOperandKind,
        ty: TypeId,
        input: Option<u16>,
        runtime_input: Option<u16>,
        output: Option<u16>,
        constant: Option<ConstantValueId>,
        symbol: Option<InlineAssemblySymbol>,
        constraint_start: u16,
        constraint_length: u16,
    ) -> Self {
        Self {
            kind,
            ty,
            input,
            runtime_input,
            output,
            constant,
            symbol,
            constraint_start,
            constraint_length,
        }
    }

    /// Returns the exact operand role.
    pub const fn kind(self) -> InlineAssemblyOperandKind {
        self.kind
    }

    /// Returns the checked source type.
    pub const fn ty(self) -> TypeId {
        self.ty
    }

    /// Returns the input-tuple ordinal consumed by this operand.
    pub const fn input(self) -> Option<u16> {
        self.input
    }

    /// Returns the compact runtime input ordinal when this operand is evaluated into MIR.
    pub const fn runtime_input(self) -> Option<u16> {
        self.runtime_input
    }

    /// Returns the output-tuple ordinal initialized by this operand.
    pub const fn output(self) -> Option<u16> {
        self.output
    }

    /// Returns the checked constant identity required by an immediate operand.
    pub const fn constant(self) -> Option<ConstantValueId> {
        self.constant
    }

    /// Returns the checked callable relocation identity required by a symbol operand.
    pub const fn symbol(self) -> Option<InlineAssemblySymbol> {
        self.symbol
    }

    /// Removes the checker-only symbol identity after it has been lowered to MIR.
    pub const fn without_symbol(mut self) -> Self {
        self.symbol = None;

        self
    }

    /// Returns the byte range of this operand's target constraint class.
    pub const fn constraint_range(self) -> (u16, u16) {
        (self.constraint_start, self.constraint_length)
    }
}

#[cfg(test)]
mod tests {
    use super::{InlineAssemblyConstraint, InlineAssemblyConstraintError, InlineAssemblyOperandKind};

    #[test]
    fn constraints_parse_their_kind_and_class() {
        assert_eq!(
            InlineAssemblyConstraint::try_parse("m").map(InlineAssemblyConstraint::kind),
            Ok(InlineAssemblyOperandKind::Memory),
        );

        assert_eq!(
            InlineAssemblyConstraint::try_parse("{rax}").map(InlineAssemblyConstraint::class),
            Ok("rax"),
        );

        assert_eq!(
            InlineAssemblyConstraint::try_parse("+{rax}").map(InlineAssemblyConstraint::explicit),
            Ok(true),
        );
    }

    #[test]
    fn constraints_name_the_structural_rule_they_break() {
        use InlineAssemblyConstraintError as Error;

        let cases = [
            ("=", Error::MissingClass),
            ("&reg", Error::ModifierInClass),
            ("=+reg", Error::ModifierInClass),
            ("r\0", Error::Nul),
            ("{rax", Error::UnclosedRegister),
            ("rax}", Error::UnopenedRegister),
            ("{}", Error::EmptyRegister),
            ("{r{ax}", Error::BraceInClass),
            ("=m", Error::ReservedClassOutput),
            ("+label", Error::ReservedClassOutput),
        ];

        for (constraint, expected) in cases {
            assert_eq!(InlineAssemblyConstraint::try_parse(constraint), Err(expected), "{constraint:?}");
        }
    }
}
