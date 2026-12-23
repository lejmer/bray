use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundOperator, CheckedExpressionTypes, OperatorTarget,
    SelectedCompoundAssignment, SelectedOperation, SemanticSelection, SemanticSelectionEntry,
};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{TypeData, TypeId};

use crate::representation::{representation_type, type_representation};
use crate::typing::selection::representation_supports_operator;
use crate::typing::inference::ExpressionTypeSession;
use crate::{CheckerRequestContext, CheckerUnitView};

#[derive(Clone, Copy)]
pub(super) struct PreparedBuiltInOperator {
    expression: BoundExpressionId,
    operator: BoundOperator,
    kind: PreparedBuiltInOperatorKind,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PreparedBuiltInOperatorKind {
    Ordinary,
    ComplexLiteral,
    CompoundAssignment,
}

impl PreparedBuiltInOperator {
    pub(super) fn for_expression(
        view: bray_bound_tree::BoundUnitView<'_>,
        expression: BoundExpressionId,
        bound: &BoundExpression,
    ) -> Option<Self> {
        let (operator, kind) = match bound {
            BoundExpression::Unary(expression) if expression.operands().len() == 1 => {
                (expression.operator(), PreparedBuiltInOperatorKind::Ordinary)
            }
            BoundExpression::Binary(binary) if binary.operands().len() == 2 => {
                let kind = if view.complex_literal_components(expression).is_some() {
                    PreparedBuiltInOperatorKind::ComplexLiteral
                } else {
                    PreparedBuiltInOperatorKind::Ordinary
                };

                (binary.operator(), kind)
            }
            BoundExpression::Assignment(expression) if expression.operands().len() == 2 => (
                expression.operator().binary_operator()?,
                PreparedBuiltInOperatorKind::CompoundAssignment,
            ),
            _ => return None,
        };

        matches!(
            operator,
            BoundOperator::LogicalNot
                | BoundOperator::LogicalAnd
                | BoundOperator::LogicalOr
                | BoundOperator::Equal
                | BoundOperator::NotEqual
                | BoundOperator::Less
                | BoundOperator::LessEqual
                | BoundOperator::Greater
                | BoundOperator::GreaterEqual
                | BoundOperator::Add
                | BoundOperator::Subtract
                | BoundOperator::Multiply
                | BoundOperator::Divide
                | BoundOperator::Remainder
                | BoundOperator::Exponentiate
                | BoundOperator::BitwiseAnd
                | BoundOperator::BitwiseOr
                | BoundOperator::BitwiseXor
                | BoundOperator::ShiftLeft
                | BoundOperator::ShiftRight
                | BoundOperator::BitwiseNot
        )
        .then_some(Self { expression, operator, kind })
    }

    pub(super) const fn expression(self) -> BoundExpressionId {
        self.expression
    }
}

pub(super) fn apply_evidence<C>(
    request: CheckerUnitView<'_, C>,
    prepared: &[PreparedBuiltInOperator],
    session: &mut ExpressionTypeSession<'_, C>,
) where
    C: CheckerRequestContext + ?Sized,
{
    let boolean = representation_type(request, RepresentationRole::ScalarBool);

    for operation in prepared {
        if operation.kind == PreparedBuiltInOperatorKind::ComplexLiteral {
            continue;
        }

        let Some(expression) = request.view().expression(operation.expression) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_evidence"
            );
        };

        if operation.kind == PreparedBuiltInOperatorKind::CompoundAssignment {
            if let Some(ty) =
                numeric_operation_type(request, operation.expression, expression, operation.operator, session)
            {
                for operand in expression.child_expressions() {
                    add_operand_expectation(request, session, operand, ty);
                }
            }

            continue;
        }

        if is_boolean_result_operator(operation.operator) {
            session.add_evidence(operation.expression, boolean);
        } else if let Some(ty) =
            numeric_operation_type(request, operation.expression, expression, operation.operator, session)
        {
            session.add_evidence(operation.expression, ty);

            for operand in expression.child_expressions() {
                session.add_expectation(operand, ty);
            }
        }

        if is_logical_operator(operation.operator) {
            for operand in expression.child_expressions() {
                session.add_expectation(operand, boolean);
            }
        }
    }
}

pub(super) fn apply_operand_expectations<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    prepared: &[PreparedBuiltInOperator],
    session: &mut ExpressionTypeSession<'_, C>,
) where
    C: CheckerRequestContext + ?Sized,
{
    for operation in prepared {
        if operation.kind == PreparedBuiltInOperatorKind::ComplexLiteral {
            continue;
        }

        let Some(source) = request.view().expression(operation.expression) else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_operand_expectations"
            );
        };

        let operands = match source {
            BoundExpression::Binary(expression) => expression.operands(),
            BoundExpression::Assignment(expression)
                if operation.kind == PreparedBuiltInOperatorKind::CompoundAssignment =>
            {
                expression.operands()
            }
            _ => continue,
        };

        let [left, right] = operands else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in apply_operand_expectations"
            );
        };

        // An operand of a type without the operator selects an implementation of its trait instead, such as
        // `u64(Multiply<Duration>)`.
        if [*left, *right]
            .into_iter()
            .any(|operand| lacks_operator(request, types, operand, operation.operator))
        {
            add_type_form_operand_expectation(request, types, session, operation.operator, *left, *right);

            continue;
        }

        if let Some(ty) = built_in_operand_type(request, types, *left, operation.operator) {
            add_operand_expectation(request, session, *right, ty);

            if operation.kind == PreparedBuiltInOperatorKind::Ordinary {
                session.add_evidence(operation.expression, result_type(request, operation.operator, ty));
            }
        } else if let Some(ty) = built_in_operand_type(request, types, *right, operation.operator) {
            add_operand_expectation(request, session, *left, ty);

            if operation.kind == PreparedBuiltInOperatorKind::Ordinary {
                session.add_evidence(operation.expression, result_type(request, operation.operator, ty));
            }
        }
    }
}

/// Both operands of a built-in comparison for a type form have the same type, so a right operand whose type is still
/// open, such as a literal or an array expression, takes the type of the left operand.
fn add_type_form_operand_expectation<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    session: &mut ExpressionTypeSession<'_, C>,
    operator: BoundOperator,
    left: BoundExpressionId,
    right: BoundExpressionId,
) where
    C: CheckerRequestContext + ?Sized,
{
    if !is_comparison_operator(operator) || types.expression(right).is_some_and(|result| !result.is_recovered()) {
        return;
    }

    let Some(left) = types.expression(left).filter(|result| !result.is_recovered()) else {
        return;
    };

    let is_type_form = matches!(
        request.semantic_values().type_data(left.ty()),
        TypeData::Nullable(_)
            | TypeData::Tuple(_)
            | TypeData::Array { .. }
            | TypeData::Slice(_)
            | TypeData::Borrow { .. }
            | TypeData::OwnedIndirection { .. }
    );

    if is_type_form {
        session.add_expectation(right, left.ty());
    }
}

pub(super) fn selections<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    prepared: &[PreparedBuiltInOperator],
) -> Vec<SemanticSelectionEntry>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut entries = Vec::with_capacity(prepared.len());

    for operation in prepared {
        let Some(result_type) = selected_result_type(request, types, operation) else {
            continue;
        };

        let target = OperatorTarget::BuiltIn(operation.operator);

        let selection = if operation.kind == PreparedBuiltInOperatorKind::CompoundAssignment {
            let Some(assignment_type) = types
                .expression(operation.expression)
                .filter(|result| !result.is_recovered())
                .map(bray_bound_tree::ExpressionTypeResult::ty)
            else {
                continue;
            };

            SelectedOperation::CompoundAssignment(SelectedCompoundAssignment::new(target, result_type, assignment_type))
        } else {
            SelectedOperation::Operator { target, result_type }
        };

        entries.push(SemanticSelectionEntry::new(
            operation.expression,
            SemanticSelection::Operation(selection),
        ));
    }

    entries
}

fn built_in_operand_type<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: BoundExpressionId,
    operator: BoundOperator,
) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let result = types.expression(expression).filter(|result| !result.is_recovered())?;

    let ty = observed_type(request, result.ty());

    type_representation(request, ty)
        .filter(|role| representation_supports_operator(*role, operator, false))
        .map(|_| ty)
}

/// Returns whether an operand has a type that is known and has no built-in operator.
fn lacks_operator<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    expression: BoundExpressionId,
    operator: BoundOperator,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    types
        .expression(expression)
        .filter(|result| !result.is_recovered())
        .is_some_and(|result| {
            type_representation(request, observed_type(request, result.ty())).is_none_or(|role| {
                role != RepresentationRole::Never && !representation_supports_operator(role, operator, false)
            })
        })
}

fn selected_result_type<C>(
    request: CheckerUnitView<'_, C>,
    types: &CheckedExpressionTypes,
    operation: &PreparedBuiltInOperator,
) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    if operation.kind == PreparedBuiltInOperatorKind::ComplexLiteral {
        let result = types.expression(operation.expression).filter(|result| !result.is_recovered())?;

        let component = type_representation(request, result.ty())?.complex_component()?;
        let component = representation_type(request, component);

        let operands = request
            .view()
            .complex_literal_components(operation.expression)
            .expect("prepared complex literal retains its source components");

        return operands
            .iter()
            .all(|operand| {
                types
                    .expression(*operand)
                    .is_some_and(|ty| !ty.is_recovered() && ty.ty() == component)
            })
            .then_some(result.ty());
    }

    let Some(expression) = request.view().expression(operation.expression) else {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in selected_result_type"
        );
    };

    let operands = expression.child_expressions().collect::<Vec<_>>();

    if operands.is_empty() || operands.len() > 2 {
        panic!(
            "Semantic-selection inputs do not describe the requested bound unit or operation category. in selected_result_type"
        );
    }

    if is_logical_operator(operation.operator) {
        for operand in &operands {
            let result = types.expression(*operand).filter(|result| !result.is_recovered())?;

            let role = type_representation(request, observed_type(request, result.ty()));

            if !matches!(role, Some(RepresentationRole::ScalarBool | RepresentationRole::Never)) {
                return None;
            }
        }

        return Some(representation_type(request, RepresentationRole::ScalarBool));
    }

    let mut operand_type = None;

    for operand in &operands {
        let result = types.expression(*operand).filter(|result| !result.is_recovered())?;

        let ty = observed_type(request, result.ty());

        // An operand that never returns fits the type of the other operand.
        if type_representation(request, ty) == Some(RepresentationRole::Never) {
            continue;
        }

        if *operand_type.get_or_insert(ty) != ty {
            return None;
        }
    }

    let operand = operand_type?;

    let role = type_representation(request, operand)?;

    let unary = operands.len() == 1 && !request.view().is_negated_literal(operation.expression);

    if !representation_supports_operator(role, operation.operator, unary) {
        return None;
    }

    Some(result_type(request, operation.operator, operand))
}

fn numeric_operation_type<C>(
    request: CheckerUnitView<'_, C>,
    expression_id: BoundExpressionId,
    expression: &BoundExpression,
    operator: BoundOperator,
    session: &mut ExpressionTypeSession<'_, C>,
) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    let unary = matches!(expression, BoundExpression::Unary(_)) && !request.view().is_negated_literal(expression_id);
    let mut operand_type = None;

    for operand in expression.child_expressions() {
        let Some(result) = session.expression_type(operand).filter(|result| !result.is_recovered()) else {
            continue;
        };

        let ty = observed_type(request, result.ty());

        match type_representation(request, ty) {
            Some(RepresentationRole::Never) => {}
            Some(role) if representation_supports_operator(role, operator, unary) => {
                operand_type.get_or_insert(ty);
            }
            _ => return None,
        }
    }

    if let Some(result) = session.expression_type(expression_id).filter(|result| !result.is_recovered())
        && type_representation(request, observed_type(request, result.ty()))
            .is_some_and(|role| representation_supports_operator(role, operator, unary))
    {
        return Some(observed_type(request, result.ty()));
    }

    if let Some(expected) = session.unique_matching_expectation(expression_id, |ty| {
        type_representation(request, ty).is_some_and(|role| representation_supports_operator(role, operator, unary))
    }) {
        return Some(expected);
    }

    operand_type
}

fn add_operand_expectation<C>(
    request: CheckerUnitView<'_, C>,
    session: &mut ExpressionTypeSession<'_, C>,
    expression: BoundExpressionId,
    expected: TypeId,
) where
    C: CheckerRequestContext + ?Sized,
{
    if let Some(actual) = session.expression_type(expression).filter(|result| !result.is_recovered())
        && observed_type(request, actual.ty()) == expected
    {
        return;
    }

    session.add_expectation(expression, expected)
}

fn observed_type<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> TypeId
where
    C: CheckerRequestContext + ?Sized,
{
    let data = request.semantic_values().type_data(ty);

    match data {
        TypeData::Borrow { target, .. } => *target,
        _ => ty,
    }
}

fn result_type<C>(request: CheckerUnitView<'_, C>, operator: BoundOperator, operand: TypeId) -> TypeId
where
    C: CheckerRequestContext + ?Sized,
{
    if is_boolean_result_operator(operator) {
        representation_type(request, RepresentationRole::ScalarBool)
    } else {
        operand
    }
}

pub(crate) const fn is_boolean_result_operator(operator: BoundOperator) -> bool {
    is_logical_operator(operator) || is_comparison_operator(operator)
}

const fn is_logical_operator(operator: BoundOperator) -> bool {
    matches!(
        operator,
        BoundOperator::LogicalNot | BoundOperator::LogicalAnd | BoundOperator::LogicalOr
    )
}

const fn is_comparison_operator(operator: BoundOperator) -> bool {
    matches!(
        operator,
        BoundOperator::Equal
            | BoundOperator::NotEqual
            | BoundOperator::Less
            | BoundOperator::LessEqual
            | BoundOperator::Greater
            | BoundOperator::GreaterEqual
    )
}
