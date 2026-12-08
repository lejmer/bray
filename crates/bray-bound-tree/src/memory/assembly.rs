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

/// One structurally parsed assembly constraint with its exact operand role.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InlineAssemblyConstraint<'constraint> {
    kind: InlineAssemblyOperandKind,
    class: &'constraint str,
    explicit: bool,
}

impl<'constraint> InlineAssemblyConstraint<'constraint> {
    /// Parses one complete structural constraint independently of target availability.
    pub fn try_parse(constraint: &'constraint str) -> Option<Self> {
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
            return Some(Self { kind, class, explicit: false });
        }

        if class.is_empty() || class.starts_with(['=', '+', '&', '*', '%']) || class.contains('\0') {
            return None;
        }

        let explicit = class.starts_with('{') || class.ends_with('}');

        let class = if explicit {
            class.strip_prefix('{')?.strip_suffix('}')?
        } else {
            class
        };

        if class.is_empty() || class.contains(['{', '}']) {
            return None;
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
            return None;
        }

        Some(Self { kind, class, explicit })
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
    ConstraintEmpty,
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
    /// An operand holds input, output, constant or symbol parts its kind does not take.
    OperandFields {
        /// Zero-based operand position.
        operand: usize,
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
    },
    /// An operand's constraint is of another kind than the operand.
    ConstraintKind {
        /// Zero-based operand position.
        operand: usize,
    },
    /// Two operands share an input, runtime input or output ordinal.
    DuplicateOrdinal {
        /// The repeated ordinal.
        ordinal: u16,
    },
    /// Input, runtime input or output ordinals skip a number.
    OrdinalGap,
    /// An operand with an output comes after an operand without one.
    OutputAfterInput {
        /// Zero-based operand position.
        operand: usize,
    },
    /// The template contains a NUL character.
    TemplateNul,
    /// The template contains a `$` placeholder without an operand number.
    TemplatePlaceholder,
    /// The template names an operand past the last one.
    TemplateOperand,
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

    /// Splits a constraint list into its exact nonempty, trimmed byte ranges.
    pub fn constraint_ranges(value: &str) -> Option<Vec<(usize, usize)>> {
        if value.is_empty() {
            return Some(Vec::new());
        }

        let mut ranges = Vec::new();
        let mut offset = 0_usize;

        for part in value.split(',') {
            let trimmed = part.trim();

            if trimmed.is_empty() {
                return None;
            }

            let leading = part.len() - part.trim_start().len();

            ranges.push((offset + leading, trimmed.len()));
            offset += part.len() + 1;
        }

        Some(ranges)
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

    /// Validates descriptor types against their selected structural operand types.
    pub fn operand_types_valid(self, inputs: &[TypeId], outputs: &[TypeId], labels: &[TypeId]) -> bool {
        if !self.value_types_valid(inputs, outputs) {
            return false;
        }

        let mut label_index = 0_usize;

        let valid = self.operands().all(|operand| {
            if operand.kind() == InlineAssemblyOperandKind::Label {
                let valid = labels.get(label_index).copied() == Some(operand.ty());

                label_index += 1;

                valid
            } else {
                true
            }
        });

        valid && label_index == labels.len()
    }

    /// Validates input and output descriptor types against selected structural value types.
    pub fn value_types_valid(self, inputs: &[TypeId], outputs: &[TypeId]) -> bool {
        self.operands().all(|operand| {
            let input_valid = operand
                .runtime_input()
                .is_none_or(|ordinal| inputs.get(usize::from(ordinal)).copied() == Some(operand.ty()));

            let output_valid = operand
                .output()
                .is_none_or(|ordinal| outputs.get(usize::from(ordinal)).copied() == Some(operand.ty()));

            input_valid && output_valid
        }) && self.operands().filter_map(InlineAssemblyOperand::runtime_input).count() == inputs.len()
            && self.operands().filter_map(InlineAssemblyOperand::output).count() == outputs.len()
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

        let ranges = Self::constraint_ranges(constraints).ok_or(InlineAssemblyContractError::ConstraintEmpty)?;

        if ranges.len() != count {
            return Err(InlineAssemblyContractError::ConstraintCount { constraints: ranges.len() });
        }

        let operands = self.operands().collect::<Vec<_>>();

        for (operand, (index, range)) in operands.iter().zip(ranges.into_iter().enumerate()) {
            let (Ok(start), Ok(length)) = (u16::try_from(range.0), u16::try_from(range.1)) else {
                return Err(InlineAssemblyContractError::ConstraintLength { operand: index });
            };

            if !operand_fields_valid(*operand) {
                return Err(InlineAssemblyContractError::OperandFields { operand: index });
            }

            if operand.constraint_range() != (start, length) {
                return Err(InlineAssemblyContractError::ConstraintSpan { operand: index });
            }

            let Some(constraint) = InlineAssemblyConstraint::try_parse(&constraints[range.0..range.0 + range.1]) else {
                return Err(InlineAssemblyContractError::ConstraintUnknown { operand: index });
            };

            if constraint.kind() != operand.kind() {
                return Err(InlineAssemblyContractError::ConstraintKind { operand: index });
            }
        }

        check_dense_ordinals(operands.iter().filter_map(|operand| operand.input()))?;
        check_dense_ordinals(operands.iter().filter_map(|operand| operand.runtime_input()))?;
        check_dense_ordinals(operands.iter().filter_map(|operand| operand.output()))?;

        if let Some(operand) = output_after_input(&operands) {
            return Err(InlineAssemblyContractError::OutputAfterInput { operand });
        }

        check_template(template, llvm_operand_count(&operands))
    }
}

fn operand_fields_valid(operand: InlineAssemblyOperand) -> bool {
    let input = operand.input().is_some();
    let runtime = operand.runtime_input().is_some();
    let output = operand.output().is_some();
    let constant = operand.constant().is_some();

    match operand.kind() {
        InlineAssemblyOperandKind::Input | InlineAssemblyOperandKind::Memory => {
            input && runtime && !output && !constant && operand.symbol().is_none()
        }
        InlineAssemblyOperandKind::LateOutput | InlineAssemblyOperandKind::Output => {
            !input && !runtime && output && !constant && operand.symbol().is_none()
        }
        InlineAssemblyOperandKind::InOut | InlineAssemblyOperandKind::EarlyInOut => {
            input && runtime && output && !constant && operand.symbol().is_none()
        }
        InlineAssemblyOperandKind::Immediate => input && !runtime && !output && constant && operand.symbol().is_none(),
        InlineAssemblyOperandKind::Symbol => input && !runtime && !output && !constant,
        InlineAssemblyOperandKind::Label => !input && !runtime && !output && !constant && operand.symbol().is_none(),
    }
}

/// Checks that ordinals name each of 0..n exactly once, where n is their count.
fn check_dense_ordinals(ordinals: impl Iterator<Item = u16>) -> Result<(), InlineAssemblyContractError> {
    let mut seen = 0_u64;
    let mut count = 0_u32;

    for ordinal in ordinals {
        let Some(bit) = 1_u64.checked_shl(u32::from(ordinal)) else {
            return Err(InlineAssemblyContractError::OrdinalGap);
        };

        if seen & bit != 0 {
            return Err(InlineAssemblyContractError::DuplicateOrdinal { ordinal });
        }

        seen |= bit;
        count += 1;
    }

    if seen == 1_u64.checked_shl(count).unwrap_or(0).wrapping_sub(1) {
        Ok(())
    } else {
        Err(InlineAssemblyContractError::OrdinalGap)
    }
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
    if template.contains('\0') {
        return Err(InlineAssemblyContractError::TemplateNul);
    }

    let bytes = template.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] != b'$' {
            index += 1;
            continue;
        }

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
            return Err(InlineAssemblyContractError::TemplatePlaceholder);
        }

        // A saturated ordinal is out of range like any other ordinal past the operands.
        let ordinal = bytes[start..index].iter().fold(0_usize, |ordinal, digit| {
            ordinal.saturating_mul(10).saturating_add(usize::from(digit - b'0'))
        });

        if ordinal >= operand_count {
            return Err(InlineAssemblyContractError::TemplateOperand);
        }

        if braced {
            if index >= bytes.len() || bytes[index] != b'}' {
                return Err(InlineAssemblyContractError::TemplatePlaceholder);
            }

            index += 1;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        InlineAssemblyConstraint, InlineAssemblyContract, InlineAssemblyContractError, InlineAssemblyOperand,
        InlineAssemblyOperandKind, MAX_INLINE_ASSEMBLY_OPERANDS, check_template,
    };
    use crate::CheckedMemoryOperationKind;
    use bray_symbols::{ConstantValueData, ConstantValueKind, SemanticValueStore, TypeData};

    #[test]
    fn template_ordinals_must_name_an_operand() {
        assert_eq!(check_template("mov $0, ${1}", 2), Ok(()));
        assert_eq!(check_template("mov $2", 2), Err(InlineAssemblyContractError::TemplateOperand));

        assert_eq!(
            check_template("mov ${99999999999999999999999}", 2),
            Err(InlineAssemblyContractError::TemplateOperand)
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
            Some(InlineAssemblyOperandKind::Memory),
        );

        assert_eq!(
            InlineAssemblyConstraint::try_parse("{rax}").map(InlineAssemblyConstraint::class),
            Some("rax"),
        );

        assert_eq!(
            InlineAssemblyConstraint::try_parse("+{rax}").map(InlineAssemblyConstraint::explicit),
            Some(true),
        );

        assert!(InlineAssemblyConstraint::try_parse("=m").is_none());
        assert!(InlineAssemblyConstraint::try_parse("{rax").is_none());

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
            Err(InlineAssemblyContractError::TemplateOperand)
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

        assert!(contract.operand_types_valid(&[ty], &[], &[]));
        assert!(!contract.operand_types_valid(&[other], &[], &[]));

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
            Err(InlineAssemblyContractError::DuplicateOrdinal { ordinal: 0 })
        );
    }
}
