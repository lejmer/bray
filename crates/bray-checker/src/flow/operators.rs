use bray_bound_tree::BoundOperator;
use bray_ir::{MirBinaryOperator, MirUnaryOperator};

/// Returns how a condition names a binary operator of a body, or `None` when conditions have no such operator.
pub(super) const fn binary_operator(operator: MirBinaryOperator) -> Option<BoundOperator> {
    Some(match operator {
        MirBinaryOperator::Add => BoundOperator::Add,
        MirBinaryOperator::Subtract => BoundOperator::Subtract,
        MirBinaryOperator::Multiply => BoundOperator::Multiply,
        MirBinaryOperator::Exponentiate => BoundOperator::Exponentiate,
        MirBinaryOperator::Divide => BoundOperator::Divide,
        MirBinaryOperator::Remainder => BoundOperator::Remainder,
        MirBinaryOperator::Equal => BoundOperator::Equal,
        MirBinaryOperator::NotEqual => BoundOperator::NotEqual,
        MirBinaryOperator::LessThan => BoundOperator::Less,
        MirBinaryOperator::LessThanOrEqual => BoundOperator::LessEqual,
        MirBinaryOperator::GreaterThan => BoundOperator::Greater,
        MirBinaryOperator::GreaterThanOrEqual => BoundOperator::GreaterEqual,
        MirBinaryOperator::BitwiseAnd => BoundOperator::BitwiseAnd,
        MirBinaryOperator::BitwiseOr => BoundOperator::BitwiseOr,
        MirBinaryOperator::BitwiseXor => BoundOperator::BitwiseXor,
        MirBinaryOperator::ShiftLeft => BoundOperator::ShiftLeft,
        MirBinaryOperator::ShiftRight => BoundOperator::ShiftRight,
        MirBinaryOperator::RealExponentiate
        | MirBinaryOperator::ComplexMultiply
        | MirBinaryOperator::ComplexDivide
        | MirBinaryOperator::ComplexExponentiate
        | MirBinaryOperator::RotateLeft
        | MirBinaryOperator::RotateRight
        | MirBinaryOperator::AddOverflows
        | MirBinaryOperator::SubtractOverflows
        | MirBinaryOperator::MultiplyOverflows => return None,
    })
}

/// Returns how a condition names a unary operator of a body, or `None` when conditions have no such operator.
pub(super) const fn unary_operator(operator: MirUnaryOperator) -> Option<BoundOperator> {
    Some(match operator {
        MirUnaryOperator::Negate => BoundOperator::Subtract,
        MirUnaryOperator::Not => BoundOperator::LogicalNot,
        MirUnaryOperator::BitwiseNot => BoundOperator::BitwiseNot,
        MirUnaryOperator::CountOnes
        | MirUnaryOperator::CountLeadingZeros
        | MirUnaryOperator::CountTrailingZeros
        | MirUnaryOperator::ReverseBytes => return None,
    })
}
