/// Typed unary operation selected during lowering.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirUnaryOperator {
    /// Numeric negation.
    Negate,
    /// Boolean negation.
    Not,
    /// Bitwise complement.
    BitwiseNot,
    /// The number of one bits in an integer.
    CountOnes,
    /// The number of zero bits above the highest one bit of an integer, or its bit width when it is zero.
    CountLeadingZeros,
    /// The number of zero bits below the lowest one bit of an integer, or its bit width when it is zero.
    CountTrailingZeros,
    /// The integer whose bytes are in the opposite order.
    ReverseBytes,
}

/// Typed binary operation selected during lowering.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirBinaryOperator {
    /// Numeric addition.
    Add,
    /// Numeric subtraction.
    Subtract,
    /// Numeric multiplication.
    Multiply,
    /// Integer exponentiation with a nonnegative exponent.
    Exponentiate,
    /// Real exponentiation through the deterministic numeric helper.
    RealExponentiate,
    /// Numeric division.
    Divide,
    /// Complex multiplication through the deterministic numeric helper.
    ComplexMultiply,
    /// Complex division through the deterministic numeric helper.
    ComplexDivide,
    /// Principal complex exponentiation through the deterministic numeric helper.
    ComplexExponentiate,
    /// Numeric remainder.
    Remainder,
    /// Equality comparison.
    Equal,
    /// Inequality comparison.
    NotEqual,
    /// Ordered less-than comparison.
    LessThan,
    /// Ordered less-than-or-equal comparison.
    LessThanOrEqual,
    /// Ordered greater-than comparison.
    GreaterThan,
    /// Ordered greater-than-or-equal comparison.
    GreaterThanOrEqual,
    /// Bitwise conjunction.
    BitwiseAnd,
    /// Bitwise disjunction.
    BitwiseOr,
    /// Bitwise exclusive disjunction.
    BitwiseXor,
    /// Left shift.
    ShiftLeft,
    /// Right shift.
    ShiftRight,
    /// Left rotation of an integer by a count reduced modulo the bit width.
    RotateLeft,
    /// Right rotation of an integer by a count reduced modulo the bit width.
    RotateRight,
    /// Whether the exact sum of two integers of one type is outside that type.
    AddOverflows,
    /// Whether the exact difference of two integers of one type is outside that type.
    SubtractOverflows,
    /// Whether the exact product of two integers of one type is outside that type.
    MultiplyOverflows,
}

impl MirBinaryOperator {
    /// Selects the representation-specific real arithmetic implementation.
    pub const fn for_real(self) -> Self {
        match self {
            Self::Exponentiate => Self::RealExponentiate,
            operator => operator,
        }
    }

    /// Selects the representation-specific complex arithmetic implementation.
    pub const fn for_complex(self) -> Self {
        match self {
            Self::Multiply => Self::ComplexMultiply,
            Self::Divide => Self::ComplexDivide,
            Self::Exponentiate => Self::ComplexExponentiate,
            operator => operator,
        }
    }

    /// Returns the operation that tells whether the exact integer result of this one is outside the operand type.
    pub const fn overflow(self) -> Option<Self> {
        match self {
            Self::Add => Some(Self::AddOverflows),
            Self::Subtract => Some(Self::SubtractOverflows),
            Self::Multiply => Some(Self::MultiplyOverflows),
            _ => None,
        }
    }

    /// Returns whether this operation tells that an exact integer result is outside the operand type.
    pub const fn tests_overflow(self) -> bool {
        matches!(self, Self::AddOverflows | Self::SubtractOverflows | Self::MultiplyOverflows)
    }

    /// Returns the linked numeric helper required by this operation.
    pub const fn runtime_role(self) -> Option<bray_runtime_interface::RuntimeAbiRole> {
        use bray_runtime_interface::RuntimeAbiRole;

        match self {
            Self::RealExponentiate => Some(RuntimeAbiRole::RealPower),
            Self::ComplexMultiply => Some(RuntimeAbiRole::ComplexMultiply),
            Self::ComplexDivide => Some(RuntimeAbiRole::ComplexDivide),
            Self::ComplexExponentiate => Some(RuntimeAbiRole::ComplexPower),
            _ => None,
        }
    }
}

/// One explicit numeric conversion selected by a standard-library operation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum MirNumericConversionKind {
    /// Discards source precision or high-order integer bits as required by the target type.
    Truncate,
}
