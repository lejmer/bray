use std::sync::Arc;

use bray_bound_tree::BoundCallResult;
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_ir::{
    MirBinaryOperator, MirBlockId, MirBlockKind, MirCall, MirCallTarget, MirEdge, MirOperand, MirOperationKind,
    MirPanicCause, MirPlace, MirProjectionKind, MirRuntimeReference, MirSourceAnchor, MirTerminatorKind,
    MirUnaryOperator, MirUnitBuilder,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::{
    AvailableCompilerKnownSymbols, CallablePhaseBehavior, CallablePhaseBehaviors, NamedTypeSymbolId,
    SemanticValueStore, StructSymbolId, TypeData, TypeId,
};

use crate::{EntryCheck, SyntheticLoweringError};

/// The operator that the built-in implementation of an integer operator trait applies.
enum Operator {
    Unary(MirUnaryOperator),
    Binary(MirBinaryOperator),
}

fn operator(hook: ImplementationHook) -> Operator {
    use ImplementationHook as Hook;
    use MirBinaryOperator as Binary;

    match hook {
        Hook::IntegerAdd => Operator::Binary(Binary::Add),
        Hook::IntegerSubtract => Operator::Binary(Binary::Subtract),
        Hook::IntegerMultiply => Operator::Binary(Binary::Multiply),
        Hook::IntegerDivide => Operator::Binary(Binary::Divide),
        Hook::IntegerRemainder => Operator::Binary(Binary::Remainder),
        Hook::IntegerExponentiate => Operator::Binary(Binary::Exponentiate),
        Hook::IntegerBitAnd => Operator::Binary(Binary::BitwiseAnd),
        Hook::IntegerBitOr => Operator::Binary(Binary::BitwiseOr),
        Hook::IntegerBitXor => Operator::Binary(Binary::BitwiseXor),
        Hook::IntegerShiftLeft => Operator::Binary(Binary::ShiftLeft),
        Hook::IntegerShiftRight => Operator::Binary(Binary::ShiftRight),
        Hook::IntegerBitNot => Operator::Unary(MirUnaryOperator::BitwiseNot),
        Hook::IntegerNegate => Operator::Unary(MirUnaryOperator::Negate),
        _ => panic!("{hook:?} isn't an integer operator"),
    }
}

/// Builds the body of a built-in integer operator implementation. A call through the operator trait doesn't check the
/// operator's asserted requirements, so the body checks each of `checks` over the borrowed operands and panics where
/// one fails. It then applies the operator, which has a result there.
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
            .unwrap_or_else(|| panic!("an integer operator body has the {role:?} representation"));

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
            commit.result().expect("an integer operator body operation has its value"),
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

    // Each operand is a borrow of an integer.
    let value = |place: &MirPlace| {
        let TypeData::Borrow { target, .. } = values.type_data(place.ty()) else {
            panic!("an integer operator borrows its operands");
        };

        MirOperand::Copy(place.clone().project(MirProjectionKind::Dereference, *target))
    };

    let operation = match (operator(hook), operands) {
        (Operator::Unary(operator), [operand]) => MirOperationKind::Unary { operator, operand: value(operand) },
        (Operator::Binary(operator), [left, right]) => {
            MirOperationKind::Binary { operator, left: value(left), right: value(right) }
        }
        _ => panic!("{hook:?} has one operand for each operator input"),
    };

    let value = push(builder, block, operation, result)?;

    builder.set_terminator(block, source.clone(), MirTerminatorKind::Return { value: Some(value) });

    Ok(())
}
