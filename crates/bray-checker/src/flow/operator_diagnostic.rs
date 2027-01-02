use std::sync::Arc;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundOperator, BoundReferenceTarget, BoundUnitKind, CheckedExpressionSemantics,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticCondition, DiagnosticConstantOperation, DiagnosticName};
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, ConstantValueData, ConstantValueKind, SymbolName, SymbolOrdinal, TypeData,
    TypeId,
};
use num_bigint::BigInt;

use crate::constant::{from_big_integer, to_big_integer};
use crate::diagnostic::expression_snippet;
use crate::execution_guarantees::{ValueName, decode_references};
use crate::portable_condition::condition_over;
use crate::typing::expression::name_receiver_capability;
use crate::typing::selection::{OperandLimits, integer_operand_limits, integer_operator_requirements};
use crate::{
    CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView, ExecutionCondition,
    ExecutionConditionKind, ReceiverCapability, execution_condition_follows,
};

/// Why the conditions of a checked operator are always available.
const INTERNED: &str = "the requirements of a checked operator belong to its semantic store";

/// Returns what the integer operator at `source` requires, as a contract of the declaration around it could state it.
/// What already holds for every value of the operands is left out.
///
/// There is no such condition when an operand is something else than an unchanged input of the declaration or a literal,
/// or when the declaration can't state one of its own, as in an implementation of a trait.
///
/// # Panics
///
/// Panics when the semantics don't belong to the unit.
pub fn operator_requirement<
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
>(
    request: CheckerUnitView<'_, C>,
    semantics: &CheckedExpressionSemantics,
    source: SyntaxAnchor,
) -> CheckerQueryResult<Option<DiagnosticCondition>, C::UpstreamError> {
    if !can_state_requirement(request) {
        return Ok(None);
    }

    let operation = request.unit().tree().expressions().find_map(|(_, expression)| {
        let (operator, operands) = match expression {
            BoundExpression::Unary(operation) => (operation.operator(), operation.operands()),
            BoundExpression::Binary(operation) => (operation.operator(), operation.operands()),
            _ => return None,
        };

        (expression.origin().source_anchor() == source).then_some((operator, operands))
    });

    let Some((operator, operands)) = operation else {
        return Ok(None);
    };

    let mut names = Vec::with_capacity(operands.len());
    let mut inputs = Vec::with_capacity(operands.len());

    for (position, operand) in (0..).zip(operands) {
        if let Some(value) = literal(request, semantics, *operand) {
            names.push(DiagnosticCondition::Source(expression_snippet(request, *operand)));
            inputs.push(ExecutionConditionKind::Literal(Arc::new(value)));
        } else if let Some(name) = input_name(request, *operand)? {
            names.push(DiagnosticCondition::Named(vec![name]));
            inputs.push(ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(position))));
        } else {
            return Ok(None);
        }
    }

    let inputs = inputs.into_iter().map(ExecutionCondition::new).collect::<Vec<_>>();

    let Some(ty) = operands
        .first()
        .and_then(|operand| semantics.types().expression(*operand))
        .map(|ty| ty.ty())
    else {
        return Ok(None);
    };

    let context = request.context();
    let values = request.semantic_values();

    let count = u32::try_from(inputs.len()).expect("an operator has few operands");

    let Some(limits) = integer_operand_limits(context, ty, count).expect(INTERNED) else {
        return Ok(None);
    };

    // Only a subtraction gives a negative number when the type of the operands has none.
    let never_negative = limits.minimum == BigInt::ZERO && operator != BoundOperator::Subtract;

    let assumptions = limits
        .terms
        .iter()
        .map(|limit| decode_references(values, *limit, &inputs))
        .collect::<Result<Vec<_>, _>>()
        .expect(INTERNED);

    let limits = named_limits(request, ty, &limits)?;
    let mut open = Vec::new();

    let requirements = integer_operator_requirements(context, operator, inputs.len() == 1, ty).expect(INTERNED);

    for (requirement, _) in requirements {
        let condition = decode_references(values, requirement, &inputs).expect(INTERNED);

        if execution_condition_follows(&condition, &assumptions) {
            continue;
        }

        let condition = condition_over(context, requirement, &names)?;

        if never_negative && is_not_negative(&condition) {
            continue;
        }

        // A condition that no input changes can't be met.
        let Some(condition) = without_settled_parts(condition) else {
            return Ok(None);
        };

        open.push(with_named_limits(condition, &limits));
    }

    Ok(open.into_iter().reduce(|left, right| DiagnosticCondition::Operation {
        operation: DiagnosticConstantOperation::LogicalAnd,
        operands: vec![left, right],
    }))
}

/// Whether the declaration around a unit can get a requirement that the unit relies on. A default value doesn't rely on
/// the requirements of its callable, and a trait member decides what its implementations can require.
fn can_state_requirement<C: CheckerRequestContext + ?Sized>(request: CheckerUnitView<'_, C>) -> bool {
    request.unit().key().kind() == BoundUnitKind::CallableBody
        && request.containing_callable().is_some_and(|callable| {
            !matches!(
                request.symbols().containing_symbol(callable.into_any()),
                Some(AnySymbolId::UnnamedTraitImplementation(_) | AnySymbolId::NamedTraitImplementation(_))
            )
        })
}

/// Leaves out the alternatives that no input changes, from a condition that doesn't hold for every input. None of them
/// holds, because the whole condition would hold otherwise. Nothing is left when no input changes the condition.
fn without_settled_parts(condition: DiagnosticCondition) -> Option<DiagnosticCondition> {
    match condition {
        DiagnosticCondition::Operation {
            operation: DiagnosticConstantOperation::LogicalOr,
            operands,
        } => operands.into_iter().filter_map(without_settled_parts).reduce(|left, right| {
            DiagnosticCondition::Operation {
                operation: DiagnosticConstantOperation::LogicalOr,
                operands: vec![left, right],
            }
        }),
        condition => reads_input(&condition).then_some(condition),
    }
}

/// Whether a requirement of an operator speaks of an input of the declaration.
fn reads_input(condition: &DiagnosticCondition) -> bool {
    match condition {
        DiagnosticCondition::Named(_) => true,
        DiagnosticCondition::Operation { operands, .. } => operands.iter().any(reads_input),
        _ => false,
    }
}

/// Writes the limits of a type by their names, such as `i32.MAX`.
fn with_named_limits(condition: DiagnosticCondition, limits: &[(String, DiagnosticCondition)]) -> DiagnosticCondition {
    match condition {
        DiagnosticCondition::Operation { operation, operands } => DiagnosticCondition::Operation {
            operation,
            operands: operands.into_iter().map(|operand| with_named_limits(operand, limits)).collect(),
        },
        DiagnosticCondition::Literal(value) => limits
            .iter()
            .find(|(limit, _)| *limit == value.to_string())
            .map_or(DiagnosticCondition::Literal(value), |(_, name)| name.clone()),
        condition => condition,
    }
}

/// Whether a condition asks for no more than a number that isn't negative.
fn is_not_negative(condition: &DiagnosticCondition) -> bool {
    matches!(
        condition,
        DiagnosticCondition::Operation { operation: DiagnosticConstantOperation::GreaterEqual, operands }
            if matches!(&operands[1], DiagnosticCondition::Literal(limit) if *limit == "0")
    )
}

/// Returns the value of an integer literal, also of one with a sign.
fn literal<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    semantics: &CheckedExpressionSemantics,
    expression: BoundExpressionId,
) -> Option<ConstantValueData> {
    if let Some(BoundExpression::Unary(operation)) = request.view().expression(expression)
        && operation.operator() == BoundOperator::Subtract
        && let [operand] = operation.operands()
    {
        let value = literal(request, semantics, *operand)?;

        let ConstantValueKind::Integer(number) = value.kind() else {
            return None;
        };

        let negated = from_big_integer(-to_big_integer(number));

        return Some(ConstantValueData::new(value.ty(), ConstantValueKind::Integer(negated)));
    }

    let literal = semantics
        .literals()
        .entries()
        .iter()
        .find(|literal| literal.expression() == expression)?;

    let value = request.semantic_values().constant_value_data(literal.value());

    // The literals of a unit are shared, so the diagnostic needs a copy.
    matches!(value.kind(), ConstantValueKind::Integer(_)).then(|| value.clone())
}

/// Returns the name of the input that an expression reads. An input that the body can change has no name that stands for
/// its value in the body.
fn input_name<C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
) -> CheckerQueryResult<Option<DiagnosticName>, C::UpstreamError> {
    let Some(BoundExpression::Name(name)) = request.view().expression(expression) else {
        return Ok(None);
    };

    let BoundReferenceTarget::Surface(symbol @ (AnySymbolId::ReceiverParameter(_) | AnySymbolId::CallableParameter(_))) =
        name.target()
    else {
        return Ok(None);
    };

    if matches!(
        name_receiver_capability(request, name.target())?,
        ReceiverCapability::Mutable | ReceiverCapability::OwnedMutable
    ) {
        return Ok(None);
    }

    Ok(match symbol {
        AnySymbolId::ReceiverParameter(_) => Some(DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword)),
        symbol => request.member_name(symbol)?.as_ref().map(DiagnosticName::of),
    })
}

/// Returns the limits of an integer type that differ from zero, each with its value and the way the source names it.
fn named_limits<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
    limits: &OperandLimits,
) -> CheckerQueryResult<Vec<(String, DiagnosticCondition)>, C::UpstreamError> {
    let TypeData::Named { definition, .. } = request.semantic_values().type_data(ty) else {
        return Ok(Vec::new());
    };

    let Some(name) = request.member_name(definition.into_any())? else {
        return Ok(Vec::new());
    };

    Ok([(&limits.minimum, "MIN"), (&limits.maximum, "MAX")]
        .into_iter()
        .filter(|(limit, _)| **limit != BigInt::ZERO)
        .map(|(limit, limit_name)| {
            let limit_name = SymbolName::try_new(limit_name).expect("a limit has a name");

            (
                limit.to_string(),
                DiagnosticCondition::Named(vec![DiagnosticName::of(&name), DiagnosticName::of(&limit_name)]),
            )
        })
        .collect())
}
