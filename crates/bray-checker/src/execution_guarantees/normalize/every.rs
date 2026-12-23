use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundGeneratorExpression, BoundOperator, BoundPatternId, BoundPatternKind,
    BoundReferenceTarget, BoundStructuredExpression, BoundStructuredExpressionKind, IterationSourceMode,
    SemanticSelection,
};
use bray_symbols::{LocalBindingSymbolId, TypeData, TypeId};

use super::calls::{array_length, sequence_length};
use super::expression::{Normalization, expression_condition};
use super::values::yielded_expression;
use crate::execution_guarantees::{ExecutionDescriptorKind, ExecutionValues};
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// The integers that a generator goes through, and what each iteration gives.
struct Positions {
    ty: TypeId,
    start: ExecutionCondition,
    end: ExecutionCondition,
    element: ExecutionCondition,
}

/// Returns the meaning of `all` or `any` over a generator that only yields a condition, when the generator goes through a
/// range of integers or the elements of an array or a slice.
pub(super) fn fold_condition<V, E>(
    normalization: &Normalization<'_, V, E>,
    fold: &BoundStructuredExpression,
) -> Option<ExecutionCondition>
where
    V: ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    let [source] = fold.operands() else {
        return None;
    };

    let view = normalization.unit.view();

    let Some(BoundExpression::Structured(source)) = view.expression(*source) else {
        return None;
    };

    let [identity] = source.operands() else {
        return None;
    };

    let Some(BoundExpression::Generator(generator)) = view.expression(*identity) else {
        return None;
    };

    // No other expression of the unit has this name, so it can stand for the integer.
    let variable = ExecutionCondition::new(K::Expression(*identity));
    let yielded = yielded_expression(normalization.unit, generator.body())?;
    let positions = source_positions(normalization, *identity, generator, &variable)?;

    let mut elements = normalization.elements.clone();

    if let Some(binding) = binding(normalization, generator.pattern())? {
        elements.insert(BoundReferenceTarget::Local(binding.into()), positions.element);
    }

    let condition = expression_condition(&Normalization { elements: &elements, ..*normalization }, yielded);
    let negated = |condition| ExecutionCondition::operation(BoundOperator::LogicalNot, vec![condition]);
    let is_any = fold.kind() == BoundStructuredExpressionKind::BooleanAnyFold;

    let condition = if is_any {
        negated(condition)
    } else {
        condition
    };

    let every = ExecutionCondition::every(&variable, positions.ty, positions.start, positions.end, &condition);

    Some(if is_any {
        negated(every)
    } else {
        every
    })
}

/// Returns the name that a pattern gives the whole element, or `None` when it takes the element apart.
fn binding<V: ?Sized, E>(
    normalization: &Normalization<'_, V, E>,
    pattern: BoundPatternId,
) -> Option<Option<LocalBindingSymbolId>> {
    let pattern = normalization
        .unit
        .view()
        .pattern(pattern)
        .expect("a checked generator retains its pattern");

    match (pattern.kind(), pattern.children(), pattern.bindings()) {
        (BoundPatternKind::Binding, [], [binding]) => Some(Some(*binding)),
        (BoundPatternKind::Discard, ..) => Some(None),
        (BoundPatternKind::Grouped, [inner], _) => self::binding(normalization, *inner),
        _ => None,
    }
}

fn source_positions<V, E>(
    normalization: &Normalization<'_, V, E>,
    identity: BoundExpressionId,
    generator: &BoundGeneratorExpression,
    variable: &ExecutionCondition,
) -> Option<Positions>
where
    V: ExecutionValues + ?Sized,
    E: Fn(BoundExpressionId) -> Option<ExecutionCondition>,
{
    let Normalization { unit, semantics, values, known, .. } = *normalization;

    let Some(SemanticSelection::Iteration(selection)) = semantics.selections().expression(identity) else {
        return None;
    };

    if generator.source_mode() == IterationSourceMode::Mutable {
        return None;
    }

    if let Some(BoundExpression::Structured(range)) = unit.view().expression(generator.source())
        && range.kind() == BoundStructuredExpressionKind::Range
        && let [start, end] = range.operands()
    {
        return Some(Positions {
            ty: selection.element_type(),
            start: expression_condition(normalization, *start),
            end: expression_condition(normalization, *end),
            element: variable.clone(),
        });
    }

    let source_type = selection.source_type();

    if !matches!(
        values.type_data(values.unborrowed_type(source_type)),
        TypeData::Array { .. } | TypeData::Slice(_)
    ) {
        return None;
    }

    let sequence = expression_condition(normalization, generator.source());

    let (length, returned) = sequence_length(values, known)?;

    let end = array_length(values, source_type, returned.ty).unwrap_or_else(|| {
        let sequence = sequence.descriptor(ExecutionDescriptorKind::Reference);

        ExecutionCondition::call(length, None, [], vec![sequence], Some(returned))
    });

    let element = sequence.element(variable.clone());

    Some(Positions {
        ty: returned.ty,
        start: ExecutionCondition::integer_literal(returned.ty, 0.into()),
        end,
        element: if matches!(values.type_data(selection.element_type()), TypeData::Borrow { .. }) {
            element.borrowed()
        } else {
            element
        },
    })
}
