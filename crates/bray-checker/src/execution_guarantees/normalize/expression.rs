use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, CheckedExpressionSemantics, OperatorTarget,
    SelectedOperation, SemanticSelection,
};
use bray_symbols::{AnyLocalSymbolId, AnySymbolId, ConstantValueKind, SemanticValueStore};

use crate::ExecutionCondition;

use super::super::equality::compares_nullable_values;
use super::calls::selected_condition;
use super::values::{constructed_condition, conversion_condition, pattern_condition};

/// The checked inputs of one normalization of a unit's expressions into execution conditions.
pub(crate) struct Normalization<'inputs, V: ?Sized, E> {
    pub(crate) unit: &'inputs BoundUnit,
    pub(crate) semantics: &'inputs CheckedExpressionSemantics,
    pub(crate) values: &'inputs SemanticValueStore,
    pub(crate) known: &'inputs bray_symbols::AvailableCompilerKnownSymbols,
    pub(crate) storage: Option<&'inputs bray_bound_tree::StoragePlan>,
    pub(crate) literals: &'inputs BTreeMap<BoundExpressionId, ExecutionCondition>,
    pub(crate) patterns:
        &'inputs BTreeMap<bray_bound_tree::BoundPatternId, crate::execution_guarantees::PatternMeaning>,
    /// Current values of places that expressions read.
    pub(crate) current: &'inputs V,
    /// Conditions that the caller already established for some expressions.
    pub(crate) evaluated: &'inputs E,
    /// What each iteration of the enclosing generators gives.
    pub(crate) elements: &'inputs BTreeMap<BoundReferenceTarget, ExecutionCondition>,
    pub(crate) predicates:
        Option<&'inputs BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>>,
}

fn is_floating_point(
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    expression: BoundExpressionId,
) -> bool {
    use bray_compiler_known::NumericRepresentationKind::{Complex, Real};

    semantics
        .types()
        .expression(expression)
        .and_then(|entry| known.type_representation(values, entry.ty()))
        .is_some_and(|role| matches!(role.numeric_kind(), Some(Real | Complex)))
}

pub(crate) fn expression_condition<V, E>(
    normalization: &Normalization<'_, V, E>,
    expression: BoundExpressionId,
) -> ExecutionCondition
where
    V: crate::execution_guarantees::ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    let Normalization {
        unit,
        semantics,
        values,
        known,
        literals,
        patterns,
        current,
        evaluated,
        ..
    } = *normalization;

    let Some(bound) = unit.view().expression(expression).filter(|bound| !bound.is_recovered()) else {
        return ExecutionCondition::unknown();
    };

    if let Some(value) = evaluated(expression) {
        return value;
    }

    if let Some(literal) = literals.get(&expression) {
        // Literal payloads are immutable and shared by the expression and flow state.
        return literal.clone();
    }

    if let Some(SemanticSelection::Operation(SelectedOperation::Member(target))) =
        semantics.selections().expression(expression)
        && let Some(term) = target.constant_reference()
    {
        let place = crate::ExecutionPlace::constant_reference(term);

        return current.get_value(&place).cloned().unwrap_or_else(|| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place)))
        });
    }

    if let Some(condition) = selected_condition(normalization, expression) {
        return condition;
    }

    if let Some(constructed) = constructed_condition(expression, bound, semantics, values, &mut |source| {
        expression_condition(normalization, source)
    }) {
        return constructed;
    }

    if let Some(condition) = pattern_condition(patterns, semantics, values, expression, bound, &mut |source| {
        expression_condition(normalization, source)
    }) {
        return condition;
    }

    if let Some(condition) = conversion_condition(expression, bound, semantics, values, &mut |source| {
        expression_condition(normalization, source)
    }) {
        return condition;
    }

    if matches!(
        semantics.selections().expression(expression),
        Some(SemanticSelection::CallableReference(_))
    ) {
        return ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));
    }

    match bound {
        BoundExpression::AnonymousCallable(_) => {
            ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
        }
        BoundExpression::Name(name) => match normalization.elements.get(&name.target()) {
            Some(element) => element.clone(),
            None => name_condition(name.target(), semantics.selections().expression(expression), current),
        },
        BoundExpression::PatternReference(reference) => normalization
            .elements
            .get(&BoundReferenceTarget::Local(reference.binding().into()))
            .or_else(|| current.get_value(&BoundReferenceTarget::Local(reference.binding().into()).into()))
            .cloned()
            .unwrap_or_else(ExecutionCondition::unknown),
        BoundExpression::MemberAccess(member) => {
            if member.selector() == Some(&bray_bound_tree::BoundMemberSelector::Target) {
                if is_box(semantics, values, member.receiver()) {
                    return ExecutionCondition::unknown();
                }

                return expression_condition(normalization, member.receiver());
            }

            if let Some(bray_bound_tree::BoundMemberSelector::TupleElement(index)) = member.selector() {
                return expression_condition(normalization, member.receiver()).project(
                    bray_bound_tree::StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(*index)),
                );
            }

            let Some(SemanticSelection::Operation(SelectedOperation::Member(target))) =
                semantics.selections().expression(expression)
            else {
                return ExecutionCondition::unknown();
            };

            if let Some(value) = current.get_value(&BoundReferenceTarget::Surface(target.member()).into()) {
                return value.clone();
            }

            if let Some(value) =
                expression_place(unit, semantics, values, expression).and_then(|place| current.get_value(&place))
            {
                return value.clone();
            }

            let Some(projection) = target.projection() else {
                return ExecutionCondition::unknown();
            };

            let receiver = expression_condition(normalization, member.receiver());

            receiver.project(projection)
        }
        BoundExpression::Unary(_) | BoundExpression::Binary(_) => {
            let (operator, operands) = match bound {
                BoundExpression::Unary(operation) => (operation.operator(), operation.operands()),
                BoundExpression::Binary(operation) => (operation.operator(), operation.operands()),
                _ => return ExecutionCondition::unknown(),
            };

            let Some(SemanticSelection::Operation(SelectedOperation::Operator { target, .. })) =
                semantics.selections().expression(expression)
            else {
                return ExecutionCondition::unknown();
            };

            if !matches!(target, OperatorTarget::BuiltIn(_)) {
                return nullable_equality(normalization, *target, operands);
            }

            // The sign of a literal folds exactly. Its checked literal already fits the negated value.
            let literal_sign = operator == bray_bound_tree::BoundOperator::Subtract
                && matches!(operands, [operand] if literals.contains_key(operand));

            if unit.key().kind().uses_machine_arithmetic()
                && !literal_sign
                && !matches!(operator,
                    bray_bound_tree::BoundOperator::Add if operands.len() == 1)
                // Division and remainder do not wrap on normal completion. Retain their
                // operation in short-circuit snapshots before an operand executes.
                // Trapping input domains are still checked at the actual operation.
                && !matches!(operator, bray_bound_tree::BoundOperator::Divide
                    | bray_bound_tree::BoundOperator::Remainder | bray_bound_tree::BoundOperator::LogicalNot
                    | bray_bound_tree::BoundOperator::LogicalAnd | bray_bound_tree::BoundOperator::LogicalOr
                    | bray_bound_tree::BoundOperator::Equal | bray_bound_tree::BoundOperator::NotEqual
                    | bray_bound_tree::BoundOperator::Less | bray_bound_tree::BoundOperator::LessEqual
                    | bray_bound_tree::BoundOperator::Greater | bray_bound_tree::BoundOperator::GreaterEqual)
            {
                return ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));
            }

            let floating = operator.equality_complement().is_some()
                && operands
                    .first()
                    .is_some_and(|operand| is_floating_point(semantics, values, known, *operand));

            let operands = operands
                .iter()
                .map(|operand| expression_condition(normalization, *operand))
                .collect();

            let operation = if floating {
                ExecutionCondition::floating_equality
            } else {
                ExecutionCondition::operation
            };

            operation(operator, operands)
        }
        BoundExpression::Structured(operation) => {
            super::values::structured_condition(normalization, expression, operation, &mut |source| {
                expression_condition(normalization, source)
            })
        }
        _ => ExecutionCondition::unknown(),
    }
}

/// Returns the condition of a comparison of nullable values with `==` or `!=`, when equal ones can replace each other.
fn nullable_equality<V, E>(
    normalization: &Normalization<'_, V, E>,
    target: OperatorTarget,
    operands: &[BoundExpressionId],
) -> ExecutionCondition
where
    V: crate::execution_guarantees::ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    let OperatorTarget::Trait { operator, fulfillment, requirement, .. } = target else {
        return ExecutionCondition::unknown();
    };

    let is_nullable_equality = operator.equality_complement().is_some()
        && compares_nullable_values(normalization.known, normalization.values, fulfillment, requirement.subject());

    let &[left, right] = operands else {
        return ExecutionCondition::unknown();
    };

    if !is_nullable_equality {
        return ExecutionCondition::unknown();
    }

    let left = expression_condition(normalization, left);
    let right = expression_condition(normalization, right);

    let right = match target.present_right_operand() {
        Some(_) => right.present(),
        None => right,
    };

    ExecutionCondition::operation(operator, vec![left, right])
}

/// Returns whether `receiver.*` names the target of a box. A place names a borrow and its target by the same path, but
/// it has no component for the target of a box, so conditions about one stay unknown.
fn is_box(semantics: &CheckedExpressionSemantics, values: &SemanticValueStore, receiver: BoundExpressionId) -> bool {
    semantics
        .types()
        .expression(receiver)
        .is_some_and(|ty| matches!(values.type_data(ty.ty()), bray_symbols::TypeData::OwnedIndirection { .. }))
}

pub(crate) fn expression_place(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    mut expression: BoundExpressionId,
) -> Option<crate::ExecutionPlace> {
    use bray_bound_tree::StorageProjection;

    let mut projections = Vec::new();

    loop {
        if let Some(SemanticSelection::Operation(SelectedOperation::Member(target))) =
            semantics.selections().expression(expression)
            && let Some(term) = target.constant_reference()
        {
            let mut place = crate::ExecutionPlace::constant_reference(term);

            for projection in projections.into_iter().rev() {
                place = place.component(projection);
            }

            return Some(place);
        }

        match unit.view().expression(expression)? {
            BoundExpression::Name(name) => {
                let mut place = match semantics.selections().expression(expression) {
                    Some(SemanticSelection::StaticReference(selection)) => {
                        crate::ExecutionPlace::static_instance(selection.clone())
                    }
                    _ => crate::ExecutionPlace::from(name.target()),
                };

                for projection in projections.into_iter().rev() {
                    place = place.component(projection);
                }

                return Some(place);
            }
            BoundExpression::PatternReference(reference) => {
                let mut place = crate::ExecutionPlace::from(BoundReferenceTarget::Local(reference.binding().into()));

                for projection in projections.into_iter().rev() {
                    place = place.component(projection);
                }

                return Some(place);
            }
            BoundExpression::MemberAccess(member) => {
                if member.selector() == Some(&bray_bound_tree::BoundMemberSelector::Target) {
                    if is_box(semantics, values, member.receiver()) {
                        return None;
                    }

                    expression = member.receiver();

                    continue;
                }

                if let Some(bray_bound_tree::BoundMemberSelector::TupleElement(index)) = member.selector() {
                    projections.push(StorageProjection::TupleElement(bray_symbols::SymbolOrdinal::new(*index)));

                    expression = member.receiver();

                    continue;
                }

                let SemanticSelection::Operation(SelectedOperation::Member(target)) =
                    semantics.selections().expression(expression)?
                else {
                    return None;
                };

                projections.push(target.projection()?);

                expression = member.receiver();
            }
            BoundExpression::Structured(operation)
                if operation.kind() == bray_bound_tree::BoundStructuredExpressionKind::ElementIndex
                    && matches!(
                        semantics.selections().expression(expression),
                        Some(SemanticSelection::Operation(SelectedOperation::Index {
                            target: bray_bound_tree::IndexTarget::ArrayElement
                                | bray_bound_tree::IndexTarget::SliceElement,
                            ..
                        }))
                    ) =>
            {
                let [receiver, index] = operation.operands() else {
                    return None;
                };

                let literal = semantics
                    .literals()
                    .entries()
                    .iter()
                    .find(|literal| literal.expression() == *index)?;

                let value = values.constant_value_data(literal.value());

                let ConstantValueKind::Integer(index) = value.kind() else {
                    return None;
                };

                let index = index.to_u64().and_then(|index| u32::try_from(index).ok())?;

                projections.push(StorageProjection::ElementFromStart(bray_symbols::SymbolOrdinal::new(index)));

                expression = *receiver;
            }
            BoundExpression::Structured(operation)
                if matches!(
                    operation.kind(),
                    bray_bound_tree::BoundStructuredExpressionKind::Borrow
                        | bray_bound_tree::BoundStructuredExpressionKind::Condition
                        | bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary
                ) =>
            {
                expression = *operation.operands().first()?;
            }
            _ => return None,
        }
    }
}

fn name_condition(
    target: BoundReferenceTarget,
    selection: Option<&SemanticSelection>,
    current: &(impl crate::execution_guarantees::ExecutionValues + ?Sized),
) -> ExecutionCondition {
    let place = match selection {
        Some(SemanticSelection::StaticReference(selection)) => {
            crate::ExecutionPlace::static_instance(selection.clone())
        }
        _ => target.into(),
    };

    if let Some(value) = current.get_value(&place) {
        // The current state and expression retain the same immutable term independently.
        return value.clone();
    }

    match target {
        BoundReferenceTarget::Surface(
            AnySymbolId::CallableParameter(_)
            | AnySymbolId::PredicateParameter(_)
            | AnySymbolId::ReceiverParameter(_)
            | AnySymbolId::GenericConstParameter(_),
        )
        | BoundReferenceTarget::Local(AnyLocalSymbolId::AnonymousCallableParameter(_))
        | BoundReferenceTarget::Entry(_) => {
            if matches!(target, BoundReferenceTarget::Surface(AnySymbolId::GenericConstParameter(_))) {
                ExecutionCondition::new(crate::ExecutionConditionKind::Input(target.into()))
            } else {
                current.formal_input(&place).unwrap_or_else(ExecutionCondition::unknown)
            }
        }
        BoundReferenceTarget::Local(AnyLocalSymbolId::PostconditionResult(_)) => ExecutionCondition::result(),
        _ => ExecutionCondition::unknown(),
    }
}
