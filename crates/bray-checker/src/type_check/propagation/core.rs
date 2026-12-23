use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundBlockId, BoundBlockItem, BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundOperator,
    BoundStructuredExpressionKind, BoundUnitView,
};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{GenericArgument, TypeData, TypeId};

use crate::representation::{representation_union_type, type_representation};
use crate::{CheckerRequestContext, CheckerUnitView};

use super::super::constraints::add_operand_expectation;
use super::super::dependencies::ExpressionTypeDependencies;
use super::super::inference::{ExpectationOrigin, ExpectedType, InferenceTypeId, TypeInferenceContext, TypeSite};
use super::super::literal::numeric_literal_accepts_type;
use super::super::region::ExpressionTypeRegions;
use super::aggregate::{
    expected_result_success, infer_array, infer_array_generator, infer_catch, infer_general_generator, infer_range,
    infer_repeated_array, infer_tuple,
};

pub(crate) fn propagate_dynamic_constraints<C>(
    request: CheckerUnitView<'_, C>,
    expressions: &[BoundExpressionId],
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    block_variables: &BTreeMap<BoundBlockId, InferenceTypeId>,
    regions: &ExpressionTypeRegions,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) -> Option<bool>
where
    C: CheckerRequestContext + ?Sized,
{
    let before = inference.revision();

    let ordered_variables = expressions
        .iter()
        .filter_map(|expression| variables.get(expression).copied().map(|variable| (*expression, variable)))
        .collect::<Vec<_>>();

    inference.check_expectations(&ordered_variables);

    if !propagate_blocks(request, block_variables, regions, variables, types, inference) {
        return None;
    }

    for &expression_id in expressions {
        if request.is_cancelled() {
            return None;
        }

        propagate_assignment(request, expression_id, variables, inference);

        propagate_control_transfer(request, expression_id, variables, regions, types, inference);

        if let Some(BoundExpression::BoxConstruction(construction)) = request.view().expression(expression_id) {
            super::box_construction::infer_box(request, expression_id, construction, variables, types, inference);

            continue;
        }

        if let Some(BoundExpression::Await(expression)) = request.view().expression(expression_id) {
            infer_await(request, expression_id, expression.operand(), variables, inference);

            continue;
        }

        if let Some(BoundExpression::Conversion(conversion)) = request.view().expression(expression_id) {
            infer_converted_literal(request, expression_id, conversion.operand(), variables, inference);

            continue;
        }

        let Some(BoundExpression::Structured(expression)) = request.view().expression(expression_id) else {
            continue;
        };

        match expression.kind() {
            BoundStructuredExpressionKind::With => {
                if let Some(&failure) = types.scoped_failures.get(&expression_id)
                    && let Some(&variable) = variables.get(&expression_id)
                    && let Some(&body) = expression.blocks().first().and_then(|body| block_variables.get(body))
                {
                    let expected_success = expected_result_success(request, variable, inference);

                    if let Some(success) = expected_success {
                        inference.add_expectation(body, success);
                    }

                    if let Some(success) = inference.evidence(body) {
                        let success = if success == types.never {
                            expected_success.map_or(success, |expected| expected.ty)
                        } else {
                            success
                        };

                        // A recovered body has already reported why its result is unknown.
                        let result = if success == types.error || inference.is_recovered(body) {
                            types.error
                        } else {
                            representation_union_type(request, RepresentationRole::Result, [success, failure])
                        };

                        inference.add_evidence(variable, result, expression_id);
                    }
                }
            }
            BoundStructuredExpressionKind::Tuple => {
                infer_tuple(request, expression_id, expression.operands(), variables, types, inference)
            }
            BoundStructuredExpressionKind::Array => {
                infer_array(request, expression_id, expression.operands(), variables, types, inference)
            }
            BoundStructuredExpressionKind::RepeatedArray => {
                infer_repeated_array(request, expression_id, expression.operands(), variables, types, inference)
            }
            BoundStructuredExpressionKind::Range => {
                infer_range(request, expression_id, expression.operands(), variables, types, inference)
            }
            BoundStructuredExpressionKind::ArrayGenerator => {
                infer_array_generator(request, expression_id, expression, variables, regions, types, inference)
            }
            BoundStructuredExpressionKind::GeneralGenerator => {
                infer_general_generator(request, expression_id, expression, variables, regions, inference)
            }
            BoundStructuredExpressionKind::Catch => {
                infer_catch(request, expression_id, expression, variables, block_variables, types, inference)
            }
            BoundStructuredExpressionKind::Absence => infer_absence(request, expression_id, variables, inference),
            BoundStructuredExpressionKind::Borrow => {
                infer_borrow(request, expression_id, expression, variables, inference)
            }
            BoundStructuredExpressionKind::NullablePropagation | BoundStructuredExpressionKind::ResultPropagation => {
                infer_propagation(request, expression_id, expression, variables, inference)
            }
            _ => {}
        }
    }

    Some(inference.revision() != before)
}

/// A conversion's target type is the expected type of a numeric literal that it converts, also under a sign or a
/// complement, when the literal adapts to it.
fn infer_converted_literal<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    operand: BoundExpressionId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(target) = variables.get(&expression).and_then(|variable| inference.evidence(*variable)) else {
        return;
    };

    if literal_adapts_to(request, operand, target) {
        add_operand_expectation(
            request,
            Some(operand),
            Some(ExpectedType::of_place(target)),
            variables,
            inference,
        );
    }
}

/// Whether a numeric literal, also under a sign or a complement, adapts to a type of its own literal family.
fn literal_adapts_to<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId, ty: TypeId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    match request.view().expression(expression) {
        Some(BoundExpression::Unary(unary))
            if matches!(
                unary.operator(),
                BoundOperator::Add | BoundOperator::Subtract | BoundOperator::BitwiseNot
            ) =>
        {
            unary
                .operands()
                .first()
                .is_some_and(|operand| literal_adapts_to(request, *operand, ty))
        }
        _ => numeric_literal_accepts_type(request, expression, ty),
    }
}

fn infer_await<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
    operand: BoundExpressionId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(variable) = variables.get(&expression).copied() else {
        return;
    };

    let Some(operand_variable) = variables.get(&operand).copied() else {
        return;
    };

    if let Some(future) = inference.evidence(operand_variable) {
        let completion = request.available_compiler_known_symbols().unary_representation_argument(
            request.semantic_values(),
            RepresentationRole::Future,
            future,
        );

        if let Some(completion) = completion {
            inference.add_evidence(variable, completion, expression);
        }
    }

    // What the completed value goes to can decide the generic arguments of the operand. A mismatch belongs to the
    // completed value and not to the future.
    let Some(completion) = inference.unique_expectation(variable) else {
        return;
    };

    let Some(future) = request
        .available_compiler_known_symbols()
        .unary_representation_type(
            request.semantic_values(),
            RepresentationRole::Future,
            completion.ty,
        ).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in infer_await: {error:?}"))
    else {
        return ;
    };

    let future = ExpectedType { ty: future, origin: ExpectationOrigin::Enclosing };

    add_operand_expectation(request, Some(operand), Some(future), variables, inference);
}

fn infer_absence<C>(
    request: CheckerUnitView<'_, C>,
    expression_id: BoundExpressionId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(variable) = variables.get(&expression_id).copied() else {
        return;
    };

    let expected = inference.unique_matching_expectation(variable, |ty| {
        let data = request.semantic_values().type_data(ty);

        matches!(data, TypeData::Nullable(_))
    });

    if let Some(expected) = expected {
        inference.add_evidence(variable, expected.ty, expression_id);
    }
}

fn infer_propagation<C>(
    request: CheckerUnitView<'_, C>,
    expression_id: BoundExpressionId,
    expression: &bray_bound_tree::BoundStructuredExpression,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(variable) = variables.get(&expression_id).copied() else {
        return;
    };

    let Some(operand) = expression.operands().first() else {
        return;
    };

    let Some(operand_variable) = variables.get(operand).copied() else {
        return;
    };

    if inference.is_recovered(operand_variable) {
        inference.mark_recovered(variable);

        return;
    }

    let Some(operand_type) = inference.evidence(operand_variable) else {
        return;
    };

    let data = request.semantic_values().type_data(operand_type);

    if expression.kind() == BoundStructuredExpressionKind::NullablePropagation {
        if let TypeData::Nullable(success) = data {
            inference.add_evidence(variable, *success, expression_id);
        }

        return;
    }

    let TypeData::Named { substitution, .. } = data else {
        return;
    };

    if !matches!(
        type_representation(request, operand_type),
        Some(RepresentationRole::Result | RepresentationRole::RunResult)
    ) {
        return;
    }

    let substitution = request.semantic_values().generic_substitution_data(*substitution);

    let Some(GenericArgument::Type(success)) = substitution.bindings().first().map(|binding| binding.argument()) else {
        return;
    };

    inference.add_evidence(variable, success, expression_id);
}

fn infer_borrow<C>(
    request: CheckerUnitView<'_, C>,
    expression_id: BoundExpressionId,
    expression: &bray_bound_tree::BoundStructuredExpression,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(kind) = expression.borrow_kind() else {
        return;
    };

    let Some(operand) = expression.operands().first().copied() else {
        return;
    };

    let Some(operand_variable) = variables.get(&operand).copied() else {
        return;
    };

    let Some(variable) = variables.get(&expression_id).copied() else {
        return;
    };

    let operand_type = inference.evidence(operand_variable);

    let expected = inference.unique_matching_expectation(variable, |ty| {
        let data = request.semantic_values().type_data(ty);

        matches!(data, TypeData::Borrow { kind: expected, .. } if *expected == kind)
    });

    let expected = expected.or_else(|| {
        let evidence = inference.evidence(variable).filter(|ty| {
            let data = request.semantic_values().type_data(*ty);

            matches!(data, TypeData::Borrow { kind: selected, target }
            if *selected == kind && matches!(request.semantic_values().type_data(*target), TypeData::TraitView(_)))
        })?;

        Some(ExpectedType::of_place(evidence))
    });

    if let Some(expected) = expected {
        let data = request.semantic_values().type_data(expected.ty);

        let TypeData::Borrow { target: expected_target, .. } = data else {
            return;
        };

        // The operand names the storage that is borrowed, so it must have the target type, even when it holds a
        // borrow itself. A borrow of a trait view converts the operand instead.
        if !matches!(request.semantic_values().type_data(*expected_target), TypeData::TraitView(_)) {
            let target = expected.part(*expected_target);

            add_operand_expectation(request, Some(operand), Some(target), variables, inference);
        }

        inference.add_evidence(variable, expected.ty, expression_id);

        return;
    }

    if let Some(target) = operand_type {
        let ty = request
            .semantic_values()
            .intern_type(TypeData::Borrow { kind, target }).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in infer_borrow: {error:?}"));

        inference.derive_evidence(variable, ty, expression_id);

        if inference.is_recovered(operand_variable) {
            inference.mark_recovered(variable);
        }
    }
}

fn propagate_blocks<C>(
    request: CheckerUnitView<'_, C>,
    block_variables: &BTreeMap<BoundBlockId, InferenceTypeId>,
    regions: &ExpressionTypeRegions,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    for (&block_id, &variable) in block_variables {
        if request.is_cancelled() {
            return false;
        }

        let Some(block) = request.view().block(block_id) else {
            continue;
        };

        if block.is_recovered() {
            inference.mark_recovered(variable);
        }

        let last = block.items().last().and_then(BoundBlockItem::expression);

        if regions.block_owner(block_id).is_none() {
            continue;
        }

        if last.is_some_and(|expression| {
            own_block_yield(request.view(), expression, block.origin().source_anchor().syntax())
        }) {
            continue;
        }

        let last = match last.and_then(|expression| variables.get(&expression).copied()) {
            // A call can turn out to never return once it is selected.
            Some(last) => match inference.evidence(last) {
                Some(last) => last,
                None => continue,
            },
            None => types.unit,
        };

        let ty = if last == types.never {
            types.never
        } else {
            types.unit
        };

        inference.add_evidence(variable, ty, TypeSite::BlockEnd(block_id));
    }

    true
}

fn own_block_yield(
    view: BoundUnitView<'_>,
    expression: BoundExpressionId,
    target: bray_declarations::SyntaxAnchor,
) -> bool {
    let Some(BoundExpression::ControlTransfer(transfer)) = view.expression(expression) else {
        return false;
    };

    transfer.kind() == BoundControlTransferKind::Yield && transfer.target() == Some(target)
}

fn propagate_control_transfer<C>(
    request: CheckerUnitView<'_, C>,
    expression_id: BoundExpressionId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    regions: &ExpressionTypeRegions,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::ControlTransfer(transfer)) = request.view().expression(expression_id) else {
        return;
    };

    let Some(target) = transfer.target() else {
        return;
    };

    match transfer.kind() {
        BoundControlTransferKind::Yield => {
            if let Some(region) = regions.result(target) {
                add_transfer_value(
                    request,
                    region.variable(),
                    transfer.operand(),
                    expression_id,
                    variables,
                    types,
                    inference,
                );
            }
        }
        BoundControlTransferKind::Break => {
            if let Some(variable) = regions.break_variable(target) {
                add_transfer_value(
                    request,
                    variable,
                    transfer.operand(),
                    expression_id,
                    variables,
                    types,
                    inference,
                );
            }
        }
        BoundControlTransferKind::Return | BoundControlTransferKind::Continue => {}
    }
}

fn add_transfer_value<C>(
    request: CheckerUnitView<'_, C>,
    target: InferenceTypeId,
    operand: Option<BoundExpressionId>,
    transfer: BoundExpressionId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some((operand, variable)) =
        operand.and_then(|operand| variables.get(&operand).map(|variable| (operand, *variable)))
    else {
        inference.add_evidence(target, types.unit, transfer);

        return;
    };

    let actual = inference.sourced_evidence(variable);
    let is_nullable = |ty| matches!(request.semantic_values().type_data(ty), TypeData::Nullable(_));
    let joined = inference.evidence(target);

    let is_present_joined = |ty| {
        matches!(request.semantic_values().type_data(ty), TypeData::Nullable(contained)
            if Some(*contained) == joined)
    };

    let nullable = inference
        .unique_matching_expectation(target, is_nullable)
        .or_else(|| joined_expectation(target, types, inference).filter(|expected| is_nullable(expected.ty)))
        .or_else(|| {
            let actual = actual.filter(|actual| is_present_joined(actual.ty))?;

            inference.unique_expectation(target).is_none().then_some(ExpectedType {
                ty: actual.ty,
                origin: ExpectationOrigin::Value(actual.site),
            })
        });

    if let Some(expected) = nullable {
        let site = match expected.origin {
            ExpectationOrigin::Value(site) => site,
            ExpectationOrigin::Place | ExpectationOrigin::Enclosing => transfer.into(),
        };

        // The join held the type of a present value before anything needed a nullable type.
        if is_present_joined(expected.ty) {
            inference.replace_evidence(target, expected.ty, site);
        }

        if let TypeData::Nullable(contained) = request.semantic_values().type_data(expected.ty) {
            inference.withdraw_value_expectation(variable, *contained);
        }

        add_operand_expectation(request, Some(operand), Some(expected), variables, inference);

        match actual {
            Some(actual) if !inference.accepts(expected.ty, actual.ty) => {
                inference.add_evidence(target, actual.ty, actual.site);
            }
            _ => inference.add_evidence(target, expected.ty, site),
        }

        return;
    }

    // A yielded value contributes to the join, but the join cannot change its type.
    // In particular, a never-valued operand stays never when another arm yields.
    if let Some(actual) = actual {
        inference.add_evidence(target, actual.ty, actual.site);
    }

    // What the surroundings expect decides, because the join can hold the type of this value by now.
    let expected = inference
        .unique_expectation(target)
        .or_else(|| joined_expectation(target, types, inference));

    add_operand_expectation(request, Some(operand), expected, variables, inference);

    if inference.is_recovered(variable) {
        inference.mark_recovered(target);
    }
}

/// Returns the type that a value gave a join, which the other values of the join then need too.
fn joined_expectation(
    target: InferenceTypeId,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) -> Option<ExpectedType> {
    let joined = inference
        .sourced_evidence(target)
        .filter(|joined| joined.ty != types.never && joined.ty != types.error)?;

    Some(ExpectedType {
        ty: joined.ty,
        origin: ExpectationOrigin::Value(joined.site),
    })
}

fn propagate_assignment<C>(
    request: CheckerUnitView<'_, C>,
    expression_id: BoundExpressionId,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let Some(BoundExpression::Assignment(assignment)) = request.view().expression(expression_id) else {
        return;
    };

    let [target, value] = assignment.operands() else {
        return;
    };

    let Some(target) = variables.get(target).copied() else {
        return;
    };

    let Some(expected) = inference.evidence(target) else {
        return;
    };

    let actual = variables.get(value).copied().and_then(|value| inference.evidence(value));

    let expected_data = request.semantic_values().type_data(expected);
    let expected = ExpectedType::of_place(expected);

    if assignment.operator().binary_operator().is_some() {
        if actual.is_none() {
            add_operand_expectation(request, Some(*value), Some(expected), variables, inference);
        }

        return;
    }

    if matches!(expected_data, TypeData::Nullable(element) if Some(*element) == actual) {
        return;
    }

    add_operand_expectation(request, Some(*value), Some(expected), variables, inference);
}
