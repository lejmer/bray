use std::sync::Arc;

use bray_bound_tree::BoundCallResult;
use bray_bound_tree::ConstructionTarget;
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirBinaryOperator, MirBlockId, MirBlockKind, MirCall, MirCallTarget,
    MirConstruction, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirPanicCause, MirPlace,
    MirProjectionKind, MirRuntimeReference, MirSourceAnchor, MirTerminatorKind, MirTextOperation, MirTextOperationKind,
    MirUnaryOperator, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::{
    AvailableCompilerKnownSymbols, CallablePhaseBehavior, CallablePhaseBehaviors, NamedTypeSymbolId,
    SemanticValueStore, StructSymbolId, TypeData, TypeId,
};

use crate::{EntryCheck, SyntheticLoweringError};

/// The operation that the built-in implementation of an operator trait for a scalar type applies.
enum Operator {
    Unary(MirUnaryOperator),
    Binary(MirBinaryOperator),
    Compare,
}

/// Returns the operation of `hook` on operands with the representation `role`. Reals and complex numbers have their own
/// forms of some operators.
fn operator(hook: ImplementationHook, role: RepresentationRole) -> Operator {
    use ImplementationHook as Hook;
    use MirBinaryOperator as Binary;

    let binary = |operator: Binary| {
        Operator::Binary(if role.complex_component().is_some() {
            operator.for_complex()
        } else if role.real_format().is_some() {
            operator.for_real()
        } else {
            operator
        })
    };

    match hook {
        Hook::ScalarAdd => binary(Binary::Add),
        Hook::ScalarSubtract => binary(Binary::Subtract),
        Hook::ScalarMultiply => binary(Binary::Multiply),
        Hook::ScalarDivide => binary(Binary::Divide),
        Hook::ScalarRemainder => binary(Binary::Remainder),
        Hook::ScalarExponentiate => binary(Binary::Exponentiate),
        Hook::ScalarBitAnd => binary(Binary::BitwiseAnd),
        Hook::ScalarBitOr => binary(Binary::BitwiseOr),
        Hook::ScalarBitXor => binary(Binary::BitwiseXor),
        Hook::ScalarShiftLeft => binary(Binary::ShiftLeft),
        Hook::ScalarShiftRight => binary(Binary::ShiftRight),
        Hook::ScalarEquals => binary(Binary::Equal),
        Hook::ScalarBitNot => Operator::Unary(MirUnaryOperator::BitwiseNot),
        Hook::ScalarNegate => Operator::Unary(MirUnaryOperator::Negate),
        Hook::ScalarCompare => Operator::Compare,
        _ => panic!("{hook:?} isn't a scalar operator"),
    }
}

/// Builds the body of a built-in operator implementation for a scalar type. A call through the operator trait doesn't
/// check the operator's asserted requirements, so the body checks each of `checks` over the borrowed operands and
/// panics where one fails. It then applies the operator, which has a result there.
#[expect(
    clippy::too_many_arguments,
    reason = "the body joins the semantic stores, its unit builder, its operands and their checks"
)]
pub(super) fn lower(
    builder: &mut MirUnitBuilder,
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    source: &MirSourceAnchor,
    mut block: MirBlockId,
    hook: ImplementationHook,
    operands: &[MirPlace],
    result: TypeId,
    checks: &[EntryCheck],
) -> Result<(), SyntheticLoweringError> {
    let representation = |role| {
        let symbol = symbols
            .representation_symbol::<StructSymbolId>(role)
            .unwrap_or_else(|| panic!("a scalar operator body has the {role:?} representation"));

        values
            .intern_non_generic_named_type(NamedTypeSymbolId::Struct(symbol))
            .map_err(SyntheticLoweringError::SemanticValue)
    };

    let boolean = representation(RepresentationRole::ScalarBool)?;
    let string = representation(RepresentationRole::String)?;
    let report = representation(RepresentationRole::PanicReport)?;

    // A condition is total, so its call neither panics nor cancels.
    let total = Arc::new(CallablePhaseBehaviors::synchronous(
        CallablePhaseBehavior::empty(
            values
                .empty_dependency_contract_template()
                .map_err(SyntheticLoweringError::SemanticValue)?,
        )
        .with_may_unwind(false),
    ));

    let push = |builder: &mut MirUnitBuilder, block, operation, ty| {
        let commit = builder
            .push_operation(block, source.clone(), operation, Some(ty))
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok::<_, SyntheticLoweringError>(MirOperand::Value(
            commit.result().expect("a scalar operator body operation has its value"),
        ))
    };

    for check in checks {
        let inputs = check
            .inputs
            .iter()
            .map(|position| MirOperand::Copy(operands[*position].clone()))
            .collect::<Vec<_>>();

        let call = MirCall::protocol(
            MirCallTarget::Predicate(check.predicate.clone()),
            BoundCallResult::Immediate(boolean),
            inputs,
            [],
        )
        .with_phase_behaviors(Arc::clone(&total));

        let holds = push(builder, block, MirOperationKind::Call(call), boolean)?;

        let success = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)?;

        let failure = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)?;

        builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: holds,
                then_edge: MirEdge::new(success, []),
                else_edge: MirEdge::new(failure, []),
            },
        );

        builder.mark_asserted_check(block);

        let message = check.message.map(|value| MirOperand::Constant { value, ty: string });

        let panic = push(
            builder,
            failure,
            MirOperationKind::PanicReport(MirPanicCause::Assertion(message)),
            report,
        )?;

        let runtime = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, builder.target().runtime_abi());

        builder.set_terminator(
            failure,
            source.clone(),
            MirTerminatorKind::PropagatePanic { report: panic, runtime },
        );

        block = success;
    }

    // Each operand is a borrow of a scalar.
    let operand_type = |place: &MirPlace| {
        let TypeData::Borrow { target, .. } = values.type_data(place.ty()) else {
            panic!("a scalar operator borrows its operands");
        };

        *target
    };

    let value =
        |place: &MirPlace| MirOperand::Copy(place.clone().project(MirProjectionKind::Dereference, operand_type(place)));

    let ty = operand_type(&operands[0]);

    let role = symbols
        .type_representation(values, ty)
        .unwrap_or_else(|| panic!("a scalar operator applies to a scalar type, not {ty:?}"));

    let operation = match (operator(hook, role), operands) {
        (Operator::Unary(operator), [operand]) => MirOperationKind::Unary { operator, operand: value(operand) },
        (Operator::Binary(operator), [left, right]) => {
            MirOperationKind::Binary { operator, left: value(left), right: value(right) }
        }
        (Operator::Compare, [left, right]) => {
            return compare(
                builder,
                values,
                symbols,
                source,
                block,
                [value(left), value(right)],
                boolean,
                result,
            );
        }
        _ => panic!("{hook:?} has one operand for each operator input"),
    };

    let value = push(builder, block, operation, result)?;

    builder.set_terminator(block, source.clone(), MirTerminatorKind::Return { value: Some(value) });

    Ok(())
}

/// Ends `block` by returning the `Ordering?` of two scalars: `Less`, `Greater` or `Equal` from the first operator that
/// holds, and no value when none does, which happens only when a real operand is NaN.
#[expect(
    clippy::too_many_arguments,
    reason = "the comparison joins the semantic stores, its unit builder, its operands and their result types"
)]
fn compare(
    builder: &mut MirUnitBuilder,
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    source: &MirSourceAnchor,
    mut block: MirBlockId,
    [left, right]: [MirOperand; 2],
    boolean: TypeId,
    result: TypeId,
) -> Result<(), SyntheticLoweringError> {
    let TypeData::Nullable(ordering_type) = values.type_data(result) else {
        panic!("a comparison returns `Ordering?`, not {result:?}");
    };

    let ordering_type = *ordering_type;

    let ordering = symbols
        .ordering_representation()
        .expect("a comparison body has the `Ordering` representation");

    let push = |builder: &mut MirUnitBuilder, block, operation, ty| {
        let commit = builder
            .push_operation(block, source.clone(), operation, Some(ty))
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok::<_, SyntheticLoweringError>(MirOperand::Value(
            commit.result().expect("a comparison body operation has its value"),
        ))
    };

    for (operator, variant) in [
        (MirBinaryOperator::LessThan, ordering.less_variant()),
        (MirBinaryOperator::GreaterThan, ordering.greater_variant()),
        (MirBinaryOperator::Equal, ordering.equal_variant()),
    ] {
        let holds = push(
            builder,
            block,
            MirOperationKind::Binary { operator, left: left.clone(), right: right.clone() },
            boolean,
        )?;

        let decided = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)?;

        let next = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)?;

        builder.set_terminator(
            block,
            source.clone(),
            MirTerminatorKind::Branch {
                condition: holds,
                then_edge: MirEdge::new(decided, []),
                else_edge: MirEdge::new(next, []),
            },
        );

        let variant = push(
            builder,
            decided,
            MirOperationKind::Construct(MirConstruction::new(ConstructionTarget::UnionVariant(variant), [])),
            ordering_type,
        )?;

        let present = push(
            builder,
            decided,
            MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::NullablePresent, [variant])),
            result,
        )?;

        builder.set_terminator(decided, source.clone(), MirTerminatorKind::Return { value: Some(present) });

        block = next;
    }

    let absent = MirOperand::Immediate {
        value: MirImmediateValue::NullableAbsent,
        ty: result,
    };

    builder.set_terminator(block, source.clone(), MirTerminatorKind::Return { value: Some(absent) });

    Ok(())
}

/// Builds the body of a built-in string comparison: `equals` returns whether two strings are equal, and `compare`
/// returns their order, which always exists.
pub(super) fn lower_text(
    builder: &mut MirUnitBuilder,
    values: &SemanticValueStore,
    source: &MirSourceAnchor,
    block: MirBlockId,
    hook: ImplementationHook,
    operands: &[MirPlace],
    result: TypeId,
) -> Result<(), SyntheticLoweringError> {
    let [left, right] = operands else {
        panic!("a string comparison has two operands");
    };

    let push = |builder: &mut MirUnitBuilder, operation, ty| {
        let commit = builder
            .push_operation(block, source.clone(), operation, Some(ty))
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok::<_, SyntheticLoweringError>(MirOperand::Value(
            commit.result().expect("a string comparison body operation has its value"),
        ))
    };

    let text = |kind, ty| {
        MirOperationKind::Text(MirTextOperation::new(
            kind,
            [
                MirOperand::Copy(left.clone()),
                MirOperand::Copy(right.clone()),
            ],
            [left.ty(), right.ty()],
            Some(ty),
        ))
    };

    let value = match hook {
        ImplementationHook::StringEquals => push(builder, text(MirTextOperationKind::Equals, result), result)?,
        ImplementationHook::StringCompare => {
            let TypeData::Nullable(ordering) = values.type_data(result) else {
                panic!("a comparison returns `Ordering?`, not {result:?}");
            };

            let ordering = *ordering;
            let order = push(builder, text(MirTextOperationKind::Compare, ordering), ordering)?;

            push(
                builder,
                MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::NullablePresent, [order])),
                result,
            )?
        }
        _ => panic!("{hook:?} isn't a string comparison"),
    };

    builder.set_terminator(block, source.clone(), MirTerminatorKind::Return { value: Some(value) });

    Ok(())
}
