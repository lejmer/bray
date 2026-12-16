use bray_bound_tree::BoundOperator;
use bray_compiler_known::IntegerRepresentation;
use bray_symbols::{
    AvailableCompilerKnownSymbols, ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantValueData,
    ConstantValueKind, SemanticValueStore, SemanticValueStoreError, SymbolOrdinal, TypeId,
};
use num_bigint::BigInt;

use crate::CheckerRequestContext;
use crate::representation::{representation_range, type_representation_for_context};

/// Returns the asserted requirements of a built-in integer operator on operands of type `ty`, each a condition over the
/// operands in order. See "Integer arithmetic" in `unary-and-binary-expressions.md`.
///
/// An operator whose result always exists, and an operand type that isn't an integer, have none.
pub fn integer_operator_requirements<C>(
    request: &C,
    operator: BoundOperator,
    unary: bool,
    ty: TypeId,
) -> Result<Vec<ConstantTermId>, SemanticValueStoreError>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(representation) = type_representation_for_context(request, ty) else {
        return Ok(Vec::new());
    };

    let Some(integer) = representation.integer_representation() else {
        return Ok(Vec::new());
    };

    let pointer_bits = request.selected_target().machine().pointer_width_bits().get();

    let range = representation_range(representation, pointer_bits).expect("an integer type has a range");

    let (signed, width) = match integer {
        IntegerRepresentation::Signed(width) => (true, width),
        IntegerRepresentation::Unsigned(width) => (false, width),
        IntegerRepresentation::TargetSigned => (true, pointer_bits),
        IntegerRepresentation::TargetUnsigned => (false, pointer_bits),
    };

    let terms = Terms { values: request.semantic_values(), ty };
    let minimum = range.minimum.expect("an integer type has a minimum");
    let maximum = range.maximum.expect("an integer type has a maximum");

    if unary {
        return match operator {
            // Unsigned types have no `-`, so only a signed minimum has no negation.
            BoundOperator::Subtract if signed => Ok(vec![terms.binary(
                ConstantBinaryOperation::NotEqual,
                terms.argument(0)?,
                terms.integer(minimum)?,
            )?]),
            _ => Ok(Vec::new()),
        };
    }

    let (left, right) = (terms.argument(0)?, terms.argument(1)?);

    let fits = |operation| -> Result<Vec<ConstantTermId>, SemanticValueStoreError> {
        let result = terms.binary(operation, left, right)?;

        Ok(vec![
            terms.binary(ConstantBinaryOperation::GreaterOrEqual, result, terms.integer(minimum.clone())?)?,
            terms.binary(ConstantBinaryOperation::LessOrEqual, result, terms.integer(maximum.clone())?)?,
        ])
    };

    match operator {
        BoundOperator::Add => fits(ConstantBinaryOperation::Add),
        BoundOperator::Subtract => fits(ConstantBinaryOperation::Subtract),
        BoundOperator::Multiply => fits(ConstantBinaryOperation::Multiply),
        BoundOperator::Divide | BoundOperator::Remainder => {
            let mut requirements =
                vec![terms.binary(ConstantBinaryOperation::NotEqual, right, terms.integer(BigInt::ZERO)?)?];

            // The minimum divided by -1 is one more than the maximum.
            if signed {
                let not_minimum = terms.binary(ConstantBinaryOperation::NotEqual, left, terms.integer(minimum)?)?;

                let not_negative_one =
                    terms.binary(ConstantBinaryOperation::NotEqual, right, terms.integer(BigInt::from(-1))?)?;

                requirements.push(terms.binary(ConstantBinaryOperation::LogicalOr, not_minimum, not_negative_one)?);
            }

            Ok(requirements)
        }
        BoundOperator::ShiftLeft | BoundOperator::ShiftRight => {
            let mut requirements = Vec::with_capacity(2);

            if signed {
                requirements.push(terms.binary(
                    ConstantBinaryOperation::GreaterOrEqual,
                    right,
                    terms.integer(BigInt::ZERO)?,
                )?);
            }

            requirements.push(terms.binary(
                ConstantBinaryOperation::Less,
                right,
                terms.integer(BigInt::from(width))?,
            )?);

            Ok(requirements)
        }
        BoundOperator::Exponentiate => {
            let mut requirements = Vec::with_capacity(3);

            if signed {
                requirements.push(terms.binary(
                    ConstantBinaryOperation::GreaterOrEqual,
                    right,
                    terms.integer(BigInt::ZERO)?,
                )?);
            }

            requirements.extend(fits(ConstantBinaryOperation::Exponentiate)?);

            Ok(requirements)
        }
        _ => Ok(Vec::new()),
    }
}

/// Returns what every value of the integer type `ty` satisfies, as conditions over the input at `position`. A type
/// whose width depends on the target keeps only the limits that hold on every target. Other types have none.
pub fn integer_input_limits(
    values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
    ty: TypeId,
    position: u32,
) -> Result<Vec<ConstantTermId>, SemanticValueStoreError> {
    let Some(integer) = available
        .type_representation(values, ty)
        .and_then(|representation| representation.integer_representation())
    else {
        return Ok(Vec::new());
    };

    let (minimum, maximum) = match integer {
        IntegerRepresentation::Signed(width) => {
            let limit = BigInt::from(1) << usize::from(width - 1);

            (Some(-&limit), Some(limit - 1))
        }
        IntegerRepresentation::Unsigned(width) => {
            (Some(BigInt::ZERO), Some((BigInt::from(1) << usize::from(width)) - 1))
        }
        IntegerRepresentation::TargetUnsigned => (Some(BigInt::ZERO), None),
        IntegerRepresentation::TargetSigned => (None, None),
    };

    let terms = Terms { values, ty };
    let input = terms.argument(position)?;

    [
        (ConstantBinaryOperation::GreaterOrEqual, minimum),
        (ConstantBinaryOperation::LessOrEqual, maximum),
    ]
    .into_iter()
    .filter_map(|(operation, limit)| Some((operation, limit?)))
    .map(|(operation, limit)| terms.binary(operation, input, terms.integer(limit)?))
    .collect()
}

/// Interns the parts of conditions over integer operands of one type.
struct Terms<'values> {
    values: &'values SemanticValueStore,
    ty: TypeId,
}

impl Terms<'_> {
    fn argument(&self, position: u32) -> Result<ConstantTermId, SemanticValueStoreError> {
        self.values
            .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(position)))
    }

    fn integer(&self, value: BigInt) -> Result<ConstantTermId, SemanticValueStoreError> {
        let value = self.values.intern_constant_value(ConstantValueData::new(
            self.ty,
            ConstantValueKind::Integer(crate::constant::from_big_integer(value)),
        ))?;

        self.values.intern_constant_term(ConstantTermData::Value(value))
    }

    fn binary(
        &self,
        operation: ConstantBinaryOperation,
        left: ConstantTermId,
        right: ConstantTermId,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        self.values
            .intern_constant_term(ConstantTermData::Binary { operation, left, right })
    }
}
