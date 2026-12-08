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

/// Maximum descriptor count retained in the compact checked operation contract.
pub const MAX_INLINE_ASSEMBLY_OPERANDS: usize = 32;

const BASE_INLINE_ASSEMBLY_CONSTANTS: usize = 5;
pub(super) const MAX_INLINE_ASSEMBLY_CONTRACT_CONSTANTS: usize =
    BASE_INLINE_ASSEMBLY_CONSTANTS + MAX_INLINE_ASSEMBLY_OPERANDS;

/// Compile-time identities forming one exactly checked inline-assembly contract.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InlineAssemblyContract {
    template: ConstantValueId,
    constraints: ConstantValueId,
    clobbers: ConstantValueId,
    features: ConstantValueId,
    options: ConstantValueId,
    operands: [Option<InlineAssemblyOperand>; MAX_INLINE_ASSEMBLY_OPERANDS],
    operand_count: u8,
}

/// Why an inline assembly contract is not structurally valid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InlineAssemblyContractError {
    /// The operand count does not match the filled operand slots.
    OperandSlots,
    /// The constraint list has an empty part.
    ConstraintEmpty {
        /// Byte offset where the empty part starts.
        offset: usize,
    },
    /// The constraint list has a different number of parts than there are operands.
    ConstraintCount {
        /// Number of constraint parts.
        constraints: usize,
    },
    /// A constraint starts or extends past what an operand can record.
    ConstraintLength {
        /// Zero-based operand position.
        operand: usize,
    },
    /// An operand lacks a part that its kind requires.
    OperandPartMissing {
        /// Zero-based operand position.
        operand: usize,
        /// The missing part.
        part: InlineAssemblyOperandPart,
    },
    /// An operand holds a part that its kind does not take.
    OperandPartUnexpected {
        /// Zero-based operand position.
        operand: usize,
        /// The unexpected part.
        part: InlineAssemblyOperandPart,
    },
    /// An operand records a constraint span other than its part of the constraint list.
    ConstraintSpan {
        /// Zero-based operand position.
        operand: usize,
    },
    /// An operand's constraint is not a known constraint.
    ConstraintUnknown {
        /// Zero-based operand position.
        operand: usize,
        /// Why the constraint does not parse.
        reason: InlineAssemblyConstraintError,
    },
    /// An operand's constraint is of another kind than the operand.
    ConstraintKind {
        /// Zero-based operand position.
        operand: usize,
    },
    /// Two operands share an ordinal of one sequence.
    DuplicateOrdinal {
        /// Sequence that repeats the ordinal.
        sequence: InlineAssemblyOrdinalSequence,
        /// The repeated ordinal.
        ordinal: u16,
    },
    /// An ordinal is not below the number of ordinals in its sequence, so the sequence has a gap.
    OrdinalRange {
        /// Sequence that holds the ordinal.
        sequence: InlineAssemblyOrdinalSequence,
        /// The ordinal past the sequence.
        ordinal: u16,
        /// Number of ordinals in the sequence.
        count: usize,
    },
    /// An operand with an output comes after an operand without one.
    OutputAfterInput {
        /// Zero-based operand position.
        operand: usize,
    },
    /// The template contains a NUL character.
    TemplateNul {
        /// Byte offset of the NUL character in the template.
        offset: usize,
    },
    /// The template contains a `$` placeholder without an operand number.
    TemplatePlaceholderNumber {
        /// Byte start and length of the placeholder in the template.
        placeholder: (usize, usize),
    },
    /// The template opens a `${` placeholder without closing it.
    TemplatePlaceholderUnclosed {
        /// Byte start and length of the placeholder in the template.
        placeholder: (usize, usize),
    },
    /// The template names an operand past the last one.
    TemplateOperand {
        /// Byte start and length of the placeholder in the template.
        placeholder: (usize, usize),
        /// Number of operand positions the template may name.
        count: usize,
    },
}

/// The first empty entry of a comma-separated assembly list, such as the second entry of `reg,,reg`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InlineAssemblyEmptyEntry {
    offset: usize,
}

impl InlineAssemblyEmptyEntry {
    /// Returns the byte offset where the empty entry starts in the list.
    pub const fn offset(self) -> usize {
        self.offset
    }
}

/// One optional part of an inline assembly operand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InlineAssemblyOperandPart {
    /// Position among the assembly inputs.
    Input,
    /// Position among the runtime input values.
    RuntimeInput,
    /// Position among the assembly outputs.
    Output,
    /// Immediate constant.
    Constant,
    /// Referenced symbol.
    Symbol,
}

/// One ordinal sequence that inline assembly operands number densely from zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InlineAssemblyOrdinalSequence {
    /// Assembly input positions.
    Input,
    /// Runtime input value positions.
    RuntimeInput,
    /// Assembly output positions.
    Output,
}

/// The first operand whose type differs from its selected structural type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InlineAssemblyTypeMismatch {
    /// The runtime input type differs.
    Input {
        /// Zero-based operand position.
        operand: usize,
    },
    /// The output type differs.
    Output {
        /// Zero-based operand position.
        operand: usize,
    },
    /// The label type differs.
    Label {
        /// Zero-based operand position.
        operand: usize,
    },
}

impl InlineAssemblyContract {
    /// Retains one complete structurally validated assembly contract.
    #[expect(
        clippy::too_many_arguments,
        reason = "assembly validation joins the literal identities and structural descriptors"
    )]
    pub fn try_new(
        template: ConstantValueId,
        constraints: ConstantValueId,
        clobbers: ConstantValueId,
        features: ConstantValueId,
        options: ConstantValueId,
        operands: [Option<InlineAssemblyOperand>; MAX_INLINE_ASSEMBLY_OPERANDS],
        operand_count: u8,
        template_text: &str,
        constraint_text: &str,
    ) -> Result<Self, InlineAssemblyContractError> {
        let contract = Self {
            template,
            constraints,
            clobbers,
            features,
            options,
            operands,
            operand_count,
        };

        contract.check_structure(template_text, constraint_text)?;

        Ok(contract)
    }

    /// Splits a comma-separated constraint, clobber or feature list into its exact nonempty, trimmed byte ranges.
    pub fn list_ranges(value: &str) -> Result<Vec<(usize, usize)>, InlineAssemblyEmptyEntry> {
        if value.is_empty() {
            return Ok(Vec::new());
        }

        let mut ranges = Vec::new();
        let mut offset = 0_usize;

        for part in value.split(',') {
            let trimmed = part.trim();

            if trimmed.is_empty() {
                return Err(InlineAssemblyEmptyEntry { offset });
            }

            let leading = part.len() - part.trim_start().len();

            ranges.push((offset + leading, trimmed.len()));
            offset += part.len() + 1;
        }

        Ok(ranges)
    }

    /// Returns the checked assembly-template literal identity.
    pub const fn template(self) -> ConstantValueId {
        self.template
    }

    /// Returns the checked operand-constraint literal identity.
    pub const fn constraints(self) -> ConstantValueId {
        self.constraints
    }

    /// Returns the checked clobber literal identity.
    pub const fn clobbers(self) -> ConstantValueId {
        self.clobbers
    }

    /// Returns the checked target-feature literal identity.
    pub const fn features(self) -> ConstantValueId {
        self.features
    }

    /// Returns the checked option literal identity.
    pub const fn options(self) -> ConstantValueId {
        self.options
    }

    /// Iterates the canonical checked operands in constraint order.
    pub fn operands(self) -> impl Iterator<Item = InlineAssemblyOperand> {
        self.operands.into_iter().take(usize::from(self.operand_count)).flatten()
    }

    /// Returns the same structural contract after checker symbol identities enter MIR.
    pub fn without_symbols(mut self) -> Self {
        for operand in self.operands.iter_mut().flatten() {
            *operand = operand.without_symbol();
        }

        self
    }

    /// Iterates the complete checked compile-time contract in declaration order.
    pub fn constant_values(self) -> impl Iterator<Item = ConstantValueId> {
        let mut values = [None; MAX_INLINE_ASSEMBLY_CONTRACT_CONSTANTS];
        let mut count = 0;

        for value in [
            self.template,
            self.constraints,
            self.clobbers,
            self.features,
            self.options,
        ]
        .into_iter()
        .chain(self.operands().filter_map(InlineAssemblyOperand::constant))
        {
            if !values[..count].contains(&Some(value)) {
                values[count] = Some(value);
                count += 1;
            }
        }

        values.into_iter().take(count).flatten()
    }

    /// Checks descriptor types against their selected structural operand types and names the first mismatch.
    ///
    /// The slices hold one type per runtime input, output and label of this contract.
    pub fn check_operand_types(
        self,
        inputs: &[TypeId],
        outputs: &[TypeId],
        labels: &[TypeId],
    ) -> Result<(), InlineAssemblyTypeMismatch> {
        self.check_value_types(inputs, outputs)?;

        let mut label_types = labels.iter();

        for (operand, descriptor) in self.operands().enumerate() {
            if descriptor.kind() == InlineAssemblyOperandKind::Label {
                let ty = label_types.next().expect("the caller passes one type per label");

                if *ty != descriptor.ty() {
                    return Err(InlineAssemblyTypeMismatch::Label { operand });
                }
            }
        }

        assert!(label_types.next().is_none(), "the caller passes one type per label");

        Ok(())
    }

    /// Checks input and output descriptor types against selected structural value types and names the first mismatch.
    ///
    /// The slices hold one type per runtime input and output of this contract.
    pub fn check_value_types(self, inputs: &[TypeId], outputs: &[TypeId]) -> Result<(), InlineAssemblyTypeMismatch> {
        assert_eq!(
            self.operands().filter_map(InlineAssemblyOperand::runtime_input).count(),
            inputs.len(),
            "the caller passes one type per runtime input"
        );

        assert_eq!(
            self.operands().filter_map(InlineAssemblyOperand::output).count(),
            outputs.len(),
            "the caller passes one type per output"
        );

        for (operand, descriptor) in self.operands().enumerate() {
            // Construction checked that runtime input and output ordinals are dense, so each one indexes its slice.
            if descriptor
                .runtime_input()
                .is_some_and(|ordinal| inputs[usize::from(ordinal)] != descriptor.ty())
            {
                return Err(InlineAssemblyTypeMismatch::Input { operand });
            }

            if descriptor
                .output()
                .is_some_and(|ordinal| outputs[usize::from(ordinal)] != descriptor.ty())
            {
                return Err(InlineAssemblyTypeMismatch::Output { operand });
            }
        }

        Ok(())
    }

    /// Checks the contract structure in a fixed order and names the first condition it breaks.
    fn check_structure(self, template: &str, constraints: &str) -> Result<(), InlineAssemblyContractError> {
        let count = usize::from(self.operand_count);

        if count > MAX_INLINE_ASSEMBLY_OPERANDS
            || self.operands[..count].contains(&None)
            || self.operands[count..].iter().any(Option::is_some)
        {
            return Err(InlineAssemblyContractError::OperandSlots);
        }

        let ranges = Self::list_ranges(constraints)
            .map_err(|entry| InlineAssemblyContractError::ConstraintEmpty { offset: entry.offset() })?;

        if ranges.len() != count {
            return Err(InlineAssemblyContractError::ConstraintCount { constraints: ranges.len() });
        }

        let operands = self.operands().collect::<Vec<_>>();

        for (operand, (index, range)) in operands.iter().zip(ranges.into_iter().enumerate()) {
            let (Ok(start), Ok(length)) = (u16::try_from(range.0), u16::try_from(range.1)) else {
                return Err(InlineAssemblyContractError::ConstraintLength { operand: index });
            };

            check_operand_parts(*operand, index)?;

            if operand.constraint_range() != (start, length) {
                return Err(InlineAssemblyContractError::ConstraintSpan { operand: index });
            }

            let constraint = InlineAssemblyConstraint::try_parse(&constraints[range.0..range.0 + range.1])
                .map_err(|reason| InlineAssemblyContractError::ConstraintUnknown { operand: index, reason })?;

            if constraint.kind() != operand.kind() {
                return Err(InlineAssemblyContractError::ConstraintKind { operand: index });
            }
        }

        check_dense_ordinals(InlineAssemblyOrdinalSequence::Input, &operands, InlineAssemblyOperand::input)?;

        check_dense_ordinals(
            InlineAssemblyOrdinalSequence::RuntimeInput,
            &operands,
            InlineAssemblyOperand::runtime_input,
        )?;

        check_dense_ordinals(InlineAssemblyOrdinalSequence::Output, &operands, InlineAssemblyOperand::output)?;

        if let Some(operand) = output_after_input(&operands) {
            return Err(InlineAssemblyContractError::OutputAfterInput { operand });
        }

        check_template(template, llvm_operand_count(&operands))
    }
}

/// Checks each optional part of an operand against its kind, in part order, and names the first difference.
fn check_operand_parts(operand: InlineAssemblyOperand, index: usize) -> Result<(), InlineAssemblyContractError> {
    use InlineAssemblyOperandKind as Kind;
    use InlineAssemblyOperandPart as Part;

    // Which of input, runtime input, output and constant the kind requires. No kind requires a symbol.
    let required = match operand.kind() {
        Kind::Input | Kind::Memory => [true, true, false, false],
        Kind::LateOutput | Kind::Output => [false, false, true, false],
        Kind::InOut | Kind::EarlyInOut => [true, true, true, false],
        Kind::Immediate => [true, false, false, true],
        Kind::Symbol => [true, false, false, false],
        Kind::Label => [false, false, false, false],
    };

    let present = [
        operand.input().is_some(),
        operand.runtime_input().is_some(),
        operand.output().is_some(),
        operand.constant().is_some(),
    ];

    let parts = [
        Part::Input,
        Part::RuntimeInput,
        Part::Output,
        Part::Constant,
    ];

    for ((part, required), present) in parts.into_iter().zip(required).zip(present) {
        match (required, present) {
            (true, false) => return Err(InlineAssemblyContractError::OperandPartMissing { operand: index, part }),
            (false, true) => return Err(InlineAssemblyContractError::OperandPartUnexpected { operand: index, part }),
            _ => {}
        }
    }

    // A symbol operand names its symbol through its constraint, so only other kinds reject one.
    if operand.kind() != Kind::Symbol && operand.symbol().is_some() {
        return Err(InlineAssemblyContractError::OperandPartUnexpected { operand: index, part: Part::Symbol });
    }

    Ok(())
}

/// Checks that one sequence of ordinals names each of 0..n exactly once, where n is their count.
///
/// Without a repeat, n ordinals below n are exactly 0..n, so the first ordinal at or past n marks the gap.
fn check_dense_ordinals(
    sequence: InlineAssemblyOrdinalSequence,
    operands: &[InlineAssemblyOperand],
    ordinal: impl Fn(InlineAssemblyOperand) -> Option<u16>,
) -> Result<(), InlineAssemblyContractError> {
    let ordinals = || operands.iter().filter_map(|operand| ordinal(*operand));
    let count = ordinals().count();
    let mut seen = 0_u64;

    for ordinal in ordinals() {
        if usize::from(ordinal) >= count {
            return Err(InlineAssemblyContractError::OrdinalRange { sequence, ordinal, count });
        }

        // The ordinal is below the operand count, which the maximum keeps below the mask width.
        let bit = 1_u64 << ordinal;

        if seen & bit != 0 {
            return Err(InlineAssemblyContractError::DuplicateOrdinal { sequence, ordinal });
        }

        seen |= bit;
    }

    Ok(())
}

/// Returns the first operand with an output that comes after an operand without one.
fn output_after_input(operands: &[InlineAssemblyOperand]) -> Option<usize> {
    let mut saw_pure_input = false;

    for (index, operand) in operands.iter().enumerate() {
        let has_output = operand.output().is_some();

        if saw_pure_input && has_output {
            return Some(index);
        }

        saw_pure_input |= !has_output;
    }

    None
}

fn llvm_operand_count(operands: &[InlineAssemblyOperand]) -> usize {
    operands
        .iter()
        .map(|operand| {
            usize::from(operand.output().is_some())
                + usize::from(operand.input().is_some())
                + usize::from(operand.kind() == InlineAssemblyOperandKind::Label)
        })
        .sum()
}

/// Checks that an assembly template holds no NUL and only well-formed placeholders for existing operands.
fn check_template(template: &str, operand_count: usize) -> Result<(), InlineAssemblyContractError> {
    if let Some(offset) = template.find('\0') {
        return Err(InlineAssemblyContractError::TemplateNul { offset });
    }

    let bytes = template.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] != b'$' {
            index += 1;
            continue;
        }

        let dollar = index;

        index += 1;

        if index < bytes.len() && bytes[index] == b'$' {
            index += 1;
            continue;
        }

        let braced = index < bytes.len() && bytes[index] == b'{';

        index += usize::from(braced);

        let start = index;

        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }

        if start == index {
            return Err(InlineAssemblyContractError::TemplatePlaceholderNumber { placeholder: (dollar, index - dollar) });
        }

        if braced {
            if index >= bytes.len() || bytes[index] != b'}' {
                return Err(InlineAssemblyContractError::TemplatePlaceholderUnclosed {
                    placeholder: (dollar, index - dollar),
                });
            }

            index += 1;
        }

        // A saturated ordinal is out of range like any other ordinal past the operands.
        let ordinal = bytes[start..index - usize::from(braced)]
            .iter()
            .fold(0_usize, |ordinal, digit| {
                ordinal.saturating_mul(10).saturating_add(usize::from(digit - b'0'))
            });

        if ordinal >= operand_count {
            return Err(InlineAssemblyContractError::TemplateOperand {
                placeholder: (dollar, index - dollar),
                count: operand_count,
            });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        InlineAssemblyConstraint, InlineAssemblyConstraintError, InlineAssemblyContract, InlineAssemblyContractError,
        InlineAssemblyOperand,
        InlineAssemblyOperandKind, InlineAssemblyOperandPart, InlineAssemblyOrdinalSequence,
        InlineAssemblyTypeMismatch, MAX_INLINE_ASSEMBLY_OPERANDS, check_dense_ordinals, check_operand_parts,
        check_template,
    };
    use crate::CheckedMemoryOperationKind;
    use bray_symbols::{ConstantValueData, ConstantValueKind, SemanticValueStore, TypeData};

    #[test]
    fn template_errors_locate_the_failing_placeholder() {
        use InlineAssemblyContractError as Error;

        let cases = [
            ("mov $0, ${1}, $$2", Ok(())),
            ("mov $2", Err(Error::TemplateOperand { placeholder: (4, 2), count: 2 })),
            ("mov ${12}", Err(Error::TemplateOperand { placeholder: (4, 5), count: 2 })),
            (
                "mov ${99999999999999999999999}",
                Err(Error::TemplateOperand { placeholder: (4, 26), count: 2 }),
            ),
            ("mov $x", Err(Error::TemplatePlaceholderNumber { placeholder: (4, 1) })),
            ("mov ${x}", Err(Error::TemplatePlaceholderNumber { placeholder: (4, 2) })),
            ("mov ${0", Err(Error::TemplatePlaceholderUnclosed { placeholder: (4, 3) })),
            ("mov $0\0", Err(Error::TemplateNul { offset: 6 })),
        ];

        for (template, expected) in cases {
            assert_eq!(check_template(template, 2), expected, "{template:?}");
        }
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

    #[test]
    fn lists_locate_their_first_empty_entry() {
        assert_eq!(InlineAssemblyContract::list_ranges(""), Ok(Vec::new()));
        assert_eq!(InlineAssemblyContract::list_ranges(" =r , r"), Ok(vec![(1, 2), (6, 1)]));
        assert_eq!(InlineAssemblyContract::list_ranges("r,,r").map_err(|entry| entry.offset()), Err(2));
        assert_eq!(InlineAssemblyContract::list_ranges("r, ").map_err(|entry| entry.offset()), Err(2));
    }

    #[test]
    fn operand_parts_and_ordinals_name_the_first_broken_part() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let ty = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test assembly type must intern: {error:?}"));

        let operand = |kind, input, runtime_input, output| {
            InlineAssemblyOperand::new(kind, ty, input, runtime_input, output, None, None, 0, 1)
        };

        assert_eq!(
            check_operand_parts(operand(InlineAssemblyOperandKind::Input, Some(0), None, None), 2),
            Err(InlineAssemblyContractError::OperandPartMissing {
                operand: 2,
                part: InlineAssemblyOperandPart::RuntimeInput
            })
        );

        assert_eq!(
            check_operand_parts(operand(InlineAssemblyOperandKind::Output, None, None, Some(0)), 0),
            Ok(())
        );

        assert_eq!(
            check_operand_parts(operand(InlineAssemblyOperandKind::Label, None, None, Some(0)), 1),
            Err(InlineAssemblyContractError::OperandPartUnexpected {
                operand: 1,
                part: InlineAssemblyOperandPart::Output
            })
        );

        let outputs = [
            operand(InlineAssemblyOperandKind::Output, None, None, Some(0)),
            operand(InlineAssemblyOperandKind::Output, None, None, Some(2)),
        ];

        assert_eq!(
            check_dense_ordinals(InlineAssemblyOrdinalSequence::Output, &outputs, InlineAssemblyOperand::output),
            Err(InlineAssemblyContractError::OrdinalRange {
                sequence: InlineAssemblyOrdinalSequence::Output,
                ordinal: 2,
                count: 2,
            })
        );

        let far = [operand(
            InlineAssemblyOperandKind::Output,
            None,
            None,
            Some(u16::MAX),
        )];

        assert_eq!(
            check_dense_ordinals(InlineAssemblyOrdinalSequence::Output, &far, InlineAssemblyOperand::output),
            Err(InlineAssemblyContractError::OrdinalRange {
                sequence: InlineAssemblyOrdinalSequence::Output,
                ordinal: u16::MAX,
                count: 1,
            })
        );
    }

    #[test]
    fn inline_assembly_contract_constants_include_unique_immediates() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let ty = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test assembly type must intern: {error:?}"));

        let first = values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(false)))
            .unwrap_or_else(|error| panic!("first assembly constant must intern: {error:?}"));

        let second = values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(true)))
            .unwrap_or_else(|error| panic!("second assembly constant must intern: {error:?}"));

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        operands[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Immediate,
            ty,
            Some(0),
            None,
            None,
            Some(first),
            None,
            0,
            1,
        ));

        operands[1] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Immediate,
            ty,
            Some(1),
            None,
            None,
            Some(second),
            None,
            2,
            1,
        ));

        let contract = InlineAssemblyContract::try_new(first, first, first, first, first, operands, 2, "", "i,i")
            .unwrap_or_else(|error| panic!("test assembly contract must validate: {error:?}"));

        let operation = CheckedMemoryOperationKind::InlineAssembly {
            inputs: ty,
            output: None,
            labels: None,
            contract: contract.into(),
        };

        assert_eq!(contract.constant_values().collect::<Vec<_>>(), [first, second]);

        assert_eq!(operation.contract_constants().collect::<Vec<_>>(), [first, second]);
    }

    #[test]
    fn inline_assembly_contract_validation_rejects_malformed_external_shapes() {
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

        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let ty = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test assembly type must intern: {error:?}"));

        let constant = values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(false)))
            .unwrap_or_else(|error| panic!("test assembly constant must intern: {error:?}"));

        let mut operands = [None; MAX_INLINE_ASSEMBLY_OPERANDS];

        operands[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(0),
            Some(0),
            None,
            None,
            None,
            0,
            3,
        ));

        let valid = |operands, count, template, constraints| {
            InlineAssemblyContract::try_new(
                constant,
                constant,
                constant,
                constant,
                constant,
                operands,
                count,
                template,
                constraints,
            )
        };

        assert!(valid(operands, 1, "use $0", "reg").is_ok());

        assert_eq!(
            valid(operands, 1, "use $1", "reg"),
            Err(InlineAssemblyContractError::TemplateOperand { placeholder: (4, 2), count: 1 })
        );

        let mut reserved_register = operands;

        reserved_register[0] = Some(InlineAssemblyOperand::new(
            InlineAssemblyOperandKind::Input,
            ty,
            Some(0),
            Some(0),
            None,
            None,
            None,
            0,
            1,
        ));

        assert_eq!(
            valid(reserved_register, 1, "", "m"),
            Err(InlineAssemblyContractError::ConstraintKind { operand: 0 })
        );

        let contract = valid(operands, 1, "", "reg")
            .unwrap_or_else(|error| panic!("valid assembly contract must be available: {error:?}"));

        let other = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("different assembly type must intern: {error:?}"));

        assert_eq!(contract.check_operand_types(&[ty], &[], &[]), Ok(()));

        assert_eq!(
            contract.check_operand_types(&[other], &[], &[]),
            Err(InlineAssemblyTypeMismatch::Input { operand: 0 })
        );

        let mut sparse = operands;

        sparse[0] = None;
        sparse[1] = operands[0];
        assert_eq!(valid(sparse, 2, "", "reg,reg"), Err(InlineAssemblyContractError::OperandSlots));

        let mut duplicate_runtime = operands;

        duplicate_runtime[1] = operands[0].map(|operand| {
            InlineAssemblyOperand::new(operand.kind(), operand.ty(), Some(1), Some(0), None, None, None, 4, 3)
        });

        assert_eq!(
            valid(duplicate_runtime, 2, "", "reg,reg"),
            Err(InlineAssemblyContractError::DuplicateOrdinal {
                sequence: InlineAssemblyOrdinalSequence::RuntimeInput,
                ordinal: 0,
            })
        );
    }
}
