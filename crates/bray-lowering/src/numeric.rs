use bray_compiler_known::ImplementationHook;
use bray_ir::{MirBinaryOperator, MirImmediateValue, MirNumericConversionKind, MirOperand, MirOperationKind};
use bray_symbols::{
    AvailableCompilerKnownSymbols, CallableInstanceData, ConstantValueData, ConstantValueKind, NumericTruncation,
    SemanticValueStore, TypeId,
};

pub(crate) fn can_lower_directly(
    values: &SemanticValueStore,
    callable: bray_symbols::CallableInstanceData,
    hook: ImplementationHook,
) -> bool {
    hook == ImplementationHook::NumericTruncate || values.substitution_is_concrete(callable.substitution())
}

/// Answers a numeric policy's question about its type arguments, for a call whose type arguments are concrete.
pub(crate) fn type_query(
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    callable: CallableInstanceData,
    hook: ImplementationHook,
    pointer_width: u16,
) -> bool {
    match hook {
        ImplementationHook::NumericInteger => {
            bray_symbols::integer_policy_representation(values, symbols, callable).is_some()
        }
        ImplementationHook::NumericTruncationSupported => {
            NumericTruncation::for_instance(values, symbols, callable, pointer_width).is_some()
        }
        _ => panic!("numeric policy {hook:?} isn't a question about its type arguments"),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "a numeric value joins semantic stores, the checked callable, its hook, target width, input and emission"
)]
pub(crate) fn lower_numeric_value<E>(
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    callable: CallableInstanceData,
    hook: ImplementationHook,
    pointer_width: u16,
    input: Option<(MirOperand, TypeId)>,
    result: TypeId,
    mut emit: impl FnMut(MirOperationKind, TypeId) -> Result<MirOperand, E>,
    value_error: impl Fn(bray_symbols::SemanticValueStoreError) -> E,
) -> Result<MirOperand, E> {
    let boolean = |value| MirOperand::Immediate {
        value: MirImmediateValue::Boolean(value),
        ty: result,
    };

    if matches!(
        hook,
        ImplementationHook::NumericTruncationSupported | ImplementationHook::NumericInteger
    ) {
        assert!(input.is_none(), "numeric type query has no value arguments");

        return Ok(boolean(type_query(values, symbols, callable, hook, pointer_width)));
    }

    let Some((input, ty)) = input else {
        panic!("numeric value operation retains its one scalar input");
    };

    if hook == ImplementationHook::NumericTruncate {
        return emit(
            MirOperationKind::NumericConversion {
                kind: MirNumericConversionKind::Truncate,
                operand: input,
                contract: None,
            },
            result,
        );
    }

    assert_eq!(hook, ImplementationHook::NumericTruncationDomain);

    let plan = NumericTruncation::for_instance(values, symbols, callable, pointer_width)
        .expect("checked numeric policy satisfies its supported scalar type constraint");

    let NumericTruncation::RealToInteger { minimum, minimum_inclusive, maximum, .. } = plan else {
        return Ok(boolean(true));
    };

    let bound = |bits| {
        values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Real(bits)))
            .map(|value| MirOperand::Constant { value, ty })
    };

    let minimum = bound(minimum).map_err(&value_error)?;
    let maximum = bound(maximum).map_err(value_error)?;

    let lower = emit(
        MirOperationKind::Binary {
            operator: if minimum_inclusive {
                MirBinaryOperator::GreaterThanOrEqual
            } else {
                MirBinaryOperator::GreaterThan
            },
            left: input.clone(),
            right: minimum,
        },
        result,
    )?;

    let upper = emit(
        MirOperationKind::Binary {
            operator: MirBinaryOperator::LessThan,
            left: input,
            right: maximum,
        },
        result,
    )?;

    emit(
        MirOperationKind::Binary {
            operator: MirBinaryOperator::BitwiseAnd,
            left: lower,
            right: upper,
        },
        result,
    )
}
