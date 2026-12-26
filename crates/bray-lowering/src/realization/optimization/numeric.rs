use std::collections::BTreeMap;

use bray_bound_tree::BoundOperator;
use bray_ir::{
    MirAggregateKind, MirBinaryOperator, MirNullableQueryKind, MirOperationKind, MirStorageId, MirUnaryOperator,
    MirValueId,
};
use bray_symbols::{ConstantValueData, ConstantValueKind, TypeData, TypeId};

use super::super::ConcreteMirContext;
use super::analysis::{Scalar, ScalarAnalysis, unresolved};

impl<C: ConcreteMirContext> ScalarAnalysis<'_, C> {
    pub(super) fn operation(
        &self,
        result: MirValueId,
        kind: &MirOperationKind,
        local: &BTreeMap<MirStorageId, Scalar>,
    ) -> Result<Scalar, C::Error> {
        match kind {
            MirOperationKind::Unary { operator: MirUnaryOperator::Not, operand } => {
                let state = self.operand(operand, local);

                Ok(self
                    .boolean(state)
                    .map_or_else(|| unresolved(state), |value| Scalar::Boolean(!value)))
            }
            MirOperationKind::Unary { operator, operand } => {
                let state = self.operand(operand, local);

                let Scalar::Constant(value) = state else {
                    return Ok(unresolved(state));
                };

                let data = self.values.constant_value_data(value);

                let ConstantValueKind::Integer(integer) = data.kind() else {
                    return Ok(Scalar::Overdefined);
                };

                let Some(role) = self.integer_role(data.ty()) else {
                    return Ok(Scalar::Overdefined);
                };

                let operator = match operator {
                    MirUnaryOperator::Negate => BoundOperator::Subtract,
                    MirUnaryOperator::BitwiseNot => BoundOperator::BitwiseNot,
                    MirUnaryOperator::Not => unreachable!("boolean negation handled above"),
                    MirUnaryOperator::CountOnes
                    | MirUnaryOperator::CountLeadingZeros
                    | MirUnaryOperator::CountTrailingZeros
                    | MirUnaryOperator::ReverseBytes => return Ok(Scalar::Overdefined),
                };

                let folded = self.context.fold_integer_unary(operator, integer, role);

                self.intern_folded(result, Some(folded))
            }
            MirOperationKind::Binary { operator, left, right } => {
                let left = self.operand(left, local);
                let right = self.operand(right, local);

                if matches!(operator, MirBinaryOperator::Equal | MirBinaryOperator::NotEqual)
                    && let (Some(left), Some(right)) = (self.boolean(left), self.boolean(right))
                {
                    return Ok(Scalar::Boolean((left == right) == (*operator == MirBinaryOperator::Equal)));
                }

                let (Scalar::Constant(left_id), Scalar::Constant(right_id)) = (left, right) else {
                    return Ok(unresolved_pair(left, right));
                };

                let left_data = self.values.constant_value_data(left_id);
                let right_data = self.values.constant_value_data(right_id);

                let (ConstantValueKind::Integer(left), ConstantValueKind::Integer(right)) =
                    (left_data.kind(), right_data.kind())
                else {
                    return Ok(Scalar::Overdefined);
                };

                let Some(role) = self.integer_role(left_data.ty()) else {
                    return Ok(Scalar::Overdefined);
                };

                if self.integer_role(right_data.ty()) != Some(role) {
                    return Ok(Scalar::Overdefined);
                }

                let Some(operator) = bound_binary_operator(*operator) else {
                    return Ok(Scalar::Overdefined);
                };

                let representation = role.integer_representation().expect("integer role has a representation");

                let folded = self.context.fold_integer_binary(operator, left, right, representation);

                self.intern_folded(result, folded)
            }
            MirOperationKind::NumericConversion { operand, .. } => {
                let state = self.operand(operand, local);

                let Scalar::Constant(value) = state else {
                    return Ok(unresolved(state));
                };

                let data = self.values.constant_value_data(value);

                let ConstantValueKind::Integer(integer) = data.kind() else {
                    return Ok(Scalar::Overdefined);
                };

                let target_type = self.concrete_result_type(result)?;

                let (Some(source), Some(target)) = (self.integer_role(data.ty()), self.integer_role(target_type))
                else {
                    return Ok(Scalar::Overdefined);
                };

                let folded = self.context.fold_integer_truncate(
                    integer,
                    source.integer_representation().expect("integer role has a representation"),
                    target.integer_representation().expect("integer role has a representation"),
                );

                self.intern_folded(result, Some(folded))
            }
            MirOperationKind::NullableQuery(query) => {
                let state = self.nullable_operand(query.operand(), local);

                Ok(match self.nullable_present(state) {
                    Some(present) => {
                        Scalar::Boolean(present == matches!(query.kind(), MirNullableQueryKind::IsPresent))
                    }
                    None => unresolved(state),
                })
            }
            MirOperationKind::Aggregate(aggregate) if aggregate.kind() == MirAggregateKind::NullablePresent => {
                Ok(Scalar::NullablePresent)
            }
            _ => Ok(Scalar::Overdefined),
        }
    }

    fn integer_role(&self, ty: TypeId) -> Option<bray_compiler_known::RepresentationRole> {
        let data = self.values.type_data(ty);

        let TypeData::Named { definition, .. } = data else {
            return None;
        };

        self.context
            .representation_role(*definition)
            .filter(|role| role.integer_representation().is_some())
    }

    fn concrete_result_type(&self, result: MirValueId) -> Result<TypeId, C::Error> {
        let ty = self.unit.value(result).expect("valid MIR result").ty();

        self.context.substituted_type(self.instance, ty)
    }

    fn intern_folded(&self, result: MirValueId, folded: Option<ConstantValueKind>) -> Result<Scalar, C::Error> {
        let Some(folded) = folded else {
            return Ok(Scalar::Overdefined);
        };

        if let ConstantValueKind::Boolean(value) = folded {
            return Ok(Scalar::Boolean(value));
        }

        let ty = self.concrete_result_type(result)?;

        let value = self.values.intern_constant_value(ConstantValueData::new(ty, folded))?;

        Ok(Scalar::Constant(value))
    }
}

fn unresolved_pair(left: Scalar, right: Scalar) -> Scalar {
    if matches!(left, Scalar::Unknown) || matches!(right, Scalar::Unknown) {
        Scalar::Unknown
    } else {
        Scalar::Overdefined
    }
}

/// Returns the source operator behind a MIR operator. An overflow test and a rotation have none.
fn bound_binary_operator(operator: MirBinaryOperator) -> Option<BoundOperator> {
    Some(match operator {
        MirBinaryOperator::Add => BoundOperator::Add,
        MirBinaryOperator::Subtract => BoundOperator::Subtract,
        MirBinaryOperator::Multiply | MirBinaryOperator::ComplexMultiply => BoundOperator::Multiply,
        MirBinaryOperator::Divide | MirBinaryOperator::ComplexDivide => BoundOperator::Divide,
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
        MirBinaryOperator::Exponentiate
        | MirBinaryOperator::RealExponentiate
        | MirBinaryOperator::ComplexExponentiate => BoundOperator::Exponentiate,
        MirBinaryOperator::RotateLeft
        | MirBinaryOperator::RotateRight
        | MirBinaryOperator::AddOverflows
        | MirBinaryOperator::SubtractOverflows
        | MirBinaryOperator::MultiplyOverflows => return None,
    })
}
