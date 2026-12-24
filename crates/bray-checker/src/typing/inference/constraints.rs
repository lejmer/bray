use std::collections::{BTreeMap, BTreeSet};

use crate::{CheckerRequestContext, CheckerUnitRoot, CheckerUnitView, SemanticUnitContext};
use bray_bound_tree::{
    BoundBlockId, BoundControlTransferKind, BoundExpression, BoundExpressionId, BoundLiteralKind, BoundReferenceTarget,
    BoundStructuredExpressionKind,
};
use bray_compiler_known::RepresentationRole;
use bray_declarations::SyntaxAnchor;
use bray_symbols::{NamedTypeSymbolId, TypeData, TypeId};

use crate::representation::representation_type;
use crate::typing::selection::callable_shapes_match;

use super::ExpressionTypeExpectation;
use super::box_view::{expects_view, view_box};
use super::context::{ExpectedType, InferenceTypeId, TypeInferenceContext};
use super::dependencies::ExpressionTypeDependencies;
use super::literal::contextual_numeric_kind;
use super::region::{ExpressionTypeRegions, ResultRegionKind};
use super::values::{behind_trust, directly_given_values, element_values};

pub(super) fn add_intrinsic_constraints(
    expression: &BoundExpression,
    expression_id: BoundExpressionId,
    variable: InferenceTypeId,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) {
    if let BoundExpression::Conversion(conversion) = expression
        && let Some(target) = conversion.target_type()
    {
        inference.add_evidence(variable, target, expression_id);
    }

    let Some(role) = intrinsic_representation_role(expression) else {
        return;
    };

    let ty = match role {
        RepresentationRole::Unit => types.unit,
        RepresentationRole::Never => types.never,
        RepresentationRole::ScalarBool => types.boolean,
        RepresentationRole::ScalarChar => types.character,
        RepresentationRole::String => types.string,
        _ => return,
    };

    inference.add_evidence(variable, ty, expression_id);
}

fn intrinsic_representation_role(expression: &BoundExpression) -> Option<RepresentationRole> {
    match expression {
        BoundExpression::Assignment(_) | BoundExpression::Generator(_) => Some(RepresentationRole::Unit),
        BoundExpression::Literal(literal) => match literal.kind() {
            BoundLiteralKind::Boolean => Some(RepresentationRole::ScalarBool),
            BoundLiteralKind::Character => Some(RepresentationRole::ScalarChar),
            BoundLiteralKind::String => Some(RepresentationRole::String),
            BoundLiteralKind::Integer
            | BoundLiteralKind::Real
            | BoundLiteralKind::Imaginary
            | BoundLiteralKind::ByteString => None,
        },
        BoundExpression::Structured(structured) => match structured.kind() {
            BoundStructuredExpressionKind::Unit | BoundStructuredExpressionKind::Assertion => {
                Some(RepresentationRole::Unit)
            }
            BoundStructuredExpressionKind::Panic => Some(RepresentationRole::Never),
            BoundStructuredExpressionKind::PatternTest
            | BoundStructuredExpressionKind::Condition
            | BoundStructuredExpressionKind::PatternBinding => Some(RepresentationRole::ScalarBool),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn add_semantic_context_constraints<C>(
    request: CheckerUnitView<'_, C>,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    boolean: TypeId,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    // What a unit expects of its result doesn't concern a part of it.
    if request.part().is_some() {
        return;
    }

    match (request.semantic_context(), request.root()) {
        (
            SemanticUnitContext::PredicateDefinition(_) | SemanticUnitContext::TargetGate(_),
            CheckerUnitRoot::Expression(expression),
        ) => add_operand_expectation(
            request,
            Some(expression),
            Some(ExpectedType::of_place(boolean)),
            variables,
            inference,
        ),
        (
            SemanticUnitContext::Constraint(_) | SemanticUnitContext::ContractClause(_),
            CheckerUnitRoot::ExpressionSequence(block),
        ) => {
            let Some(block) = request.view().block(block) else {
                return;
            };

            // A contract assertion types its own condition.
            for expression in block
                .items()
                .iter()
                .filter_map(|item| item.expression())
                .filter(|expression| !request.is_contract_assertion(*expression))
            {
                add_operand_expectation(
                    request,
                    Some(expression),
                    Some(ExpectedType::of_place(boolean)),
                    variables,
                    inference,
                );
            }
        }
        (
            SemanticUnitContext::CallableBody(_)
            | SemanticUnitContext::AnonymousCallable(_)
            | SemanticUnitContext::RuntimeDefault(_)
            | SemanticUnitContext::ConstantTemplate(_)
            | SemanticUnitContext::EmbeddedConstant(_),
            _,
        )
        | (
            SemanticUnitContext::PredicateDefinition(_)
            | SemanticUnitContext::Constraint(_)
            | SemanticUnitContext::ContractClause(_)
            | SemanticUnitContext::TargetGate(_),
            _,
        ) => {}
    }
}

pub(super) fn add_relationship_constraints<C>(
    request: CheckerUnitView<'_, C>,
    expressions: &[BoundExpressionId],
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    block_variables: &BTreeMap<BoundBlockId, InferenceTypeId>,
    regions: &ExpressionTypeRegions,
    types: &ExpressionTypeDependencies,
    inference: &mut TypeInferenceContext,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let yielding = yielding_owners(request, expressions, regions);
    let valued_loops = valued_loops(request, expressions);

    for &expression_id in expressions {
        if request.is_cancelled() {
            return false;
        }

        let Some(expression) = request.view().expression(expression_id) else {
            continue;
        };

        let Some(variable) = variables.get(&expression_id).copied() else {
            continue;
        };

        match expression {
            BoundExpression::ControlTransfer(transfer) => {
                let ty = match transfer.kind() {
                    BoundControlTransferKind::Yield => transfer
                        .target()
                        .and_then(|target| regions.result(target))
                        .map_or(types.never, |region| match region.kind() {
                            ResultRegionKind::SingleYield => types.never,
                            ResultRegionKind::ArrayGenerator | ResultRegionKind::GeneralGenerator => types.unit,
                        }),
                    BoundControlTransferKind::Return
                    | BoundControlTransferKind::Break
                    | BoundControlTransferKind::Continue => types.never,
                };

                inference.add_evidence(variable, ty, expression_id);
            }
            BoundExpression::Block(block) => {
                if let Some(block_variable) = block_variables.get(&block.block()).copied() {
                    inference.unify(variable, block_variable);
                }
            }
            BoundExpression::Match(expression) => {
                for arm in expression.arms() {
                    add_operand_expectation(
                        request,
                        arm.guard(),
                        Some(ExpectedType::of_place(types.boolean)),
                        variables,
                        inference,
                    );

                    if let Some(block_variable) = block_variables.get(&arm.body()).copied() {
                        inference.unify(variable, block_variable);
                    }
                }
            }
            BoundExpression::For(expression) => {
                if let Some(else_block) = expression.else_body()
                    && let Some(block_variable) = block_variables.get(&else_block).copied()
                {
                    inference.unify(variable, block_variable);
                } else if !valued_loops.contains(&expression.origin().source_anchor()) {
                    inference.add_evidence(variable, types.unit, expression_id);
                }
            }
            BoundExpression::Structured(structured)
                if structured.kind() == BoundStructuredExpressionKind::Conditional =>
            {
                for condition in structured.operands() {
                    add_operand_expectation(
                        request,
                        Some(*condition),
                        Some(ExpectedType::of_place(types.boolean)),
                        variables,
                        inference,
                    );
                }

                for block in structured.blocks() {
                    if let Some(block_variable) = block_variables.get(block).copied() {
                        inference.unify(variable, block_variable);
                    }
                }

                // Without an else body, a conditional completes as `unit` when its condition fails, unless its bodies
                // yield a value. Then the failing path must be unreachable.
                if structured.blocks().len() == structured.operands().len() && !yielding.contains(&expression_id) {
                    inference.add_evidence(variable, types.unit, expression_id);
                }
            }
            BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::While => {
                add_operand_expectation(
                    request,
                    structured.operands().first().copied(),
                    Some(ExpectedType::of_place(types.boolean)),
                    variables,
                    inference,
                );

                if let Some(else_block) = structured.blocks().get(1)
                    && let Some(block_variable) = block_variables.get(else_block).copied()
                {
                    inference.unify(variable, block_variable);
                } else if !valued_loops.contains(&structured.origin().source_anchor()) {
                    inference.add_evidence(variable, types.unit, expression_id);
                }
            }
            BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::Loop => {
                inference.add_evidence(variable, types.never, expression_id);
            }
            BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::With => {
                if !types.scoped_failures.contains_key(&expression_id)
                    && let Some(block) = structured.blocks().first()
                    && let Some(block_variable) = block_variables.get(block).copied()
                {
                    inference.unify(variable, block_variable);
                }
            }
            BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::Borrow => {
                if let Some(operand) = structured.operands().first()
                    && let Some(operand) = variables.get(operand).copied()
                {
                    inference.mark_borrowed(operand);
                }
            }
            BoundExpression::Structured(structured)
                if structured.kind() == BoundStructuredExpressionKind::TrustBoundary =>
            {
                if let Some(operand) = structured.operands().first()
                    && let Some(operand) = variables.get(operand).copied()
                {
                    inference.unify(variable, operand);
                }
            }
            BoundExpression::Structured(structured)
                if matches!(
                    structured.kind(),
                    BoundStructuredExpressionKind::BooleanAllFold
                        | BoundStructuredExpressionKind::BooleanAnyFold
                        | BoundStructuredExpressionKind::PatternTest
                        | BoundStructuredExpressionKind::Condition
                        | BoundStructuredExpressionKind::PatternBinding
                ) =>
            {
                inference.add_evidence(variable, types.boolean, expression_id);
            }
            BoundExpression::Structured(structured)
                if structured.kind() == BoundStructuredExpressionKind::Assertion =>
            {
                add_operand_expectation(
                    request,
                    structured.operands().first().copied(),
                    Some(ExpectedType::of_place(types.boolean)),
                    variables,
                    inference,
                );

                let message = structured.operands().get(1).copied();

                // In a contract, `none` states that the assertion has no message.
                let absent = matches!(request.semantic_context(), SemanticUnitContext::ContractClause(_))
                    && matches!(message.and_then(|message| request.view().expression(message)),
                        Some(BoundExpression::Structured(message)) if message.kind() == BoundStructuredExpressionKind::Absence);

                let message_type = if absent {
                    request
                        .semantic_values()
                        .intern_type(TypeData::Nullable(types.string))
                        .unwrap_or_else(|error| panic!("semantic store interns the absent message type: {error:?}"))
                } else {
                    types.string
                };

                add_operand_expectation(
                    request,
                    message,
                    Some(ExpectedType::of_place(message_type)),
                    variables,
                    inference,
                );
            }
            BoundExpression::Structured(structured) if structured.kind() == BoundStructuredExpressionKind::Panic => {
                add_operand_expectation(
                    request,
                    structured.operands().first().copied(),
                    Some(ExpectedType::of_place(types.string)),
                    variables,
                    inference,
                );
            }
            _ => {}
        }
    }

    true
}

/// Returns the expressions that a `yield` in one of their bodies gives a value.
fn yielding_owners<C>(
    request: CheckerUnitView<'_, C>,
    expressions: &[BoundExpressionId],
    regions: &ExpressionTypeRegions,
) -> BTreeSet<BoundExpressionId>
where
    C: CheckerRequestContext + ?Sized,
{
    expressions
        .iter()
        .filter_map(|expression| match request.view().expression(*expression)? {
            BoundExpression::ControlTransfer(transfer) if transfer.kind() == BoundControlTransferKind::Yield => {
                Some(regions.result(transfer.target()?)?.owner())
            }
            _ => None,
        })
        .collect()
}

/// Returns the loops that a `break` gives a value. Without an else body, such a loop must not end in another way.
fn valued_loops<C>(request: CheckerUnitView<'_, C>, expressions: &[BoundExpressionId]) -> BTreeSet<SyntaxAnchor>
where
    C: CheckerRequestContext + ?Sized,
{
    expressions
        .iter()
        .filter_map(|expression| match request.view().expression(*expression)? {
            BoundExpression::ControlTransfer(transfer)
                if transfer.kind() == BoundControlTransferKind::Break && transfer.operand().is_some() =>
            {
                transfer.target()
            }
            _ => None,
        })
        .collect()
}

pub(super) fn add_operand_expectation<C>(
    request: CheckerUnitView<'_, C>,
    expression: Option<BoundExpressionId>,
    expected: Option<ExpectedType>,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) where
    C: CheckerRequestContext + ?Sized,
{
    let (Some(expression), Some(expected)) = (expression, expected) else {
        return;
    };

    add_expectations(
        request,
        [ExpressionTypeExpectation::expecting(expression, expected)],
        variables,
        inference,
    );
}

/// Returns the type `T` that a nullable type `T?` contains.
pub(super) fn contained_type<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Option<TypeId>
where
    C: CheckerRequestContext + ?Sized,
{
    match request.semantic_values().type_data(ty) {
        TypeData::Nullable(contained) => Some(*contained),
        _ => None,
    }
}

/// Whether an expression makes a value that is never nullable itself, so that it takes the type `T` where `T?` is
/// expected.
pub(crate) fn makes_present_value<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let is_construction = match request.view().expression(expression) {
        Some(BoundExpression::StructConstruction(_) | BoundExpression::BoxConstruction(_)) => true,
        Some(BoundExpression::Structured(structured)) => matches!(
            structured.kind(),
            BoundStructuredExpressionKind::Tuple
                | BoundStructuredExpressionKind::Array
                | BoundStructuredExpressionKind::RepeatedArray
                | BoundStructuredExpressionKind::Borrow
        ),
        _ => false,
    };

    is_construction
        || takes_callable_type(request, expression)
        || is_contextual_variant(request, expression)
        || contextual_numeric_kind(request, expression).is_some()
}

/// Whether an expression is a function name or a lambda, which takes the callable type that its place expects.
pub(crate) fn takes_callable_type<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    matches!(
        request.view().expression(expression),
        Some(BoundExpression::AnonymousCallable(_))
    ) || is_callable_name(request, expression)
}

pub(super) fn is_callable_name<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    matches!(request.view().expression(expression), Some(BoundExpression::Name(name))
        if matches!(name.target(), BoundReferenceTarget::Surface(symbol)
            if bray_symbols::CallableDefinitionId::try_new(symbol).is_some()))
}

pub(super) fn add_expectations<C>(
    request: CheckerUnitView<'_, C>,
    expectations: impl IntoIterator<Item = ExpressionTypeExpectation>,
    variables: &BTreeMap<BoundExpressionId, InferenceTypeId>,
    inference: &mut TypeInferenceContext,
) -> Option<()>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut initial = expectations.into_iter();
    let mut pending = Vec::new();

    while let Some(expectation) = pending.pop().or_else(|| initial.next()) {
        if request.is_cancelled() {
            return None;
        }

        let variable = variables.get(&expectation.expression()).copied().unwrap_or_else(|| {
            panic!(
                "expectation expression {:?} must have an inference variable",
                expectation.expression()
            )
        });

        let expression = request
            .view()
            .expression(expectation.expression())
            .unwrap_or_else(|| panic!("expectation expression {:?} must be committed", expectation.expression()));

        let data = request.semantic_values().type_data(expectation.ty());
        let contextual_variant = is_contextual_variant(request, expectation.expression());
        let own_type = inference.own_type(expectation.expression());
        let names_callable = inference.is_function_name(variable);

        if let TypeData::Nullable(contained) = data {
            inference.add_implicit_compatibility(expectation.ty(), *contained);

            // A value can become the present state of `T?`, but not of a `T??` that holds it two levels deep.
            let is_nested = matches!(request.semantic_values().type_data(*contained), TypeData::Nullable(_));

            if !is_nested && (names_callable || makes_present_value(request, expectation.expression())) {
                pending.push(ExpressionTypeExpectation::expecting(
                    expectation.expression(),
                    expectation.expected().part(*contained),
                ));

                continue;
            }
        }

        let is_new = inference.add_expectation(variable, expectation.expected());

        // What its place expects can change the type that a tuple or an array gets from its elements.
        if is_new && !element_values(request.view(), expectation.expression()).is_empty() {
            inference.forget_derived_evidence(variable, expectation.expression());
        }

        view_box(request, variable, inference);

        // Each value of an `if`, a block or a loop becomes the expected view before the values are compared, and the
        // elements of a tuple or an array take their expected types.
        if is_new {
            let source = behind_trust(request.view(), expectation.expression());
            let mut values = directly_given_values(request.view(), source);

            let adapts = |value: &BoundExpressionId| {
                expects_view(request, expectation.expected()) || !element_values(request.view(), *value).is_empty()
            };

            if !values.iter().any(adapts) {
                values.clear();
            }

            if !values.is_empty() {
                inference.settle_join(variable, expectation.ty());
            }

            pending.extend(
                values
                    .into_iter()
                    .map(|value| ExpressionTypeExpectation::expecting(value, expectation.expected())),
            );
        }

        // A function takes the type that its context expects. The check of the reference compares its signature with that.
        if contextual_variant {
            inference.add_evidence(variable, expectation.ty(), expectation.expression());
        }

        // A lambda does too when only the contracts can differ. They are compared once all types are known.
        if names_callable
            || own_type.is_some_and(|own| callable_shapes_match(request.semantic_values(), own, expectation.ty()))
        {
            inference.replace_own_type(variable, expectation.ty(), expectation.expression());
        }

        match (expression, data) {
            // Another value can need `T?` before the place turns out to expect `T??`.
            (BoundExpression::Structured(absence), TypeData::Nullable(_))
                if absence.kind() == BoundStructuredExpressionKind::Absence =>
            {
                let expected =
                    inference.unique_matching_expectation(variable, |ty| contained_type(request, ty).is_some());

                if let Some(expected) = expected {
                    inference.derive_evidence(variable, expected.ty, expectation.expression());
                }
            }
            // The operand is what doesn't fit when it has another type than the expected target.
            (BoundExpression::Structured(borrow), TypeData::Borrow { kind, .. })
                if borrow.kind() == BoundStructuredExpressionKind::Borrow && borrow.borrow_kind() == Some(*kind) =>
            {
                inference.replace_evidence(variable, expectation.ty(), expectation.expression());
            }
            // A box that takes its type from its operand until its context is known gets the type of the context.
            (BoundExpression::BoxConstruction(_), TypeData::OwnedIndirection { .. }) => {
                inference.replace_evidence(variable, expectation.ty(), expectation.expression());
            }
            (
                BoundExpression::StructConstruction(construction),
                TypeData::Named { definition: NamedTypeSymbolId::Struct(_), .. },
            ) if construction.head().is_none() => {
                inference.add_evidence(variable, expectation.ty(), expectation.expression());
            }
            (expression, TypeData::Named { definition: NamedTypeSymbolId::Union(expected), .. })
                if qualified_union_construction(request, expression) == Some(*expected) =>
            {
                inference.add_evidence(variable, expectation.ty(), expectation.expression());
            }
            (BoundExpression::Structured(structured), TypeData::Tuple(expected_elements))
                if structured.kind() == BoundStructuredExpressionKind::Tuple
                    && structured.operands().len() == expected_elements.len() =>
            {
                pending.extend(
                    structured
                        .operands()
                        .iter()
                        .copied()
                        .zip(expected_elements.iter().copied())
                        .map(|(expression, ty)| {
                            ExpressionTypeExpectation::expecting(expression, expectation.expected().part(ty))
                        }),
                );
            }
            (BoundExpression::Structured(structured), TypeData::Array { element, .. })
                if matches!(
                    structured.kind(),
                    BoundStructuredExpressionKind::Array | BoundStructuredExpressionKind::RepeatedArray
                ) =>
            {
                if structured.kind() == BoundStructuredExpressionKind::RepeatedArray {
                    let [value, count] = structured.operands() else {
                        continue;
                    };

                    let usize = representation_type(request, RepresentationRole::ScalarUsize);

                    pending.push(ExpressionTypeExpectation::expecting(
                        *value,
                        expectation.expected().part(*element),
                    ));

                    pending.push(ExpressionTypeExpectation::new(*count, usize));
                } else {
                    let element = expectation.expected().part(*element);

                    pending.extend(
                        structured
                            .operands()
                            .iter()
                            .copied()
                            .map(|expression| ExpressionTypeExpectation::expecting(expression, element)),
                    );
                }
            }
            (BoundExpression::Structured(structured), _)
                if structured.kind() == BoundStructuredExpressionKind::TrustBoundary =>
            {
                pending.extend(
                    structured
                        .operands()
                        .first()
                        .copied()
                        .map(|expression| ExpressionTypeExpectation::expecting(expression, expectation.expected())),
                );
            }
            _ => {}
        }
    }

    Some(())
}

fn is_contextual_variant<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    match request.view().expression(expression) {
        Some(BoundExpression::LeadingDotVariant(_) | BoundExpression::UnqualifiedVariant(_)) => true,
        Some(BoundExpression::Call(call)) => matches!(
            request.view().expression(call.callee()),
            Some(BoundExpression::LeadingDotVariant(_) | BoundExpression::UnqualifiedVariant(_))
        ),
        _ => false,
    }
}

fn qualified_union_construction<C>(
    request: CheckerUnitView<'_, C>,
    expression: &BoundExpression,
) -> Option<bray_symbols::UnionSymbolId>
where
    C: CheckerRequestContext + ?Sized,
{
    let member = match expression {
        BoundExpression::MemberAccess(member) => member,
        BoundExpression::Call(call) => {
            let BoundExpression::MemberAccess(member) = request.view().expression(call.callee())? else {
                return None;
            };

            member
        }
        _ => return None,
    };

    let BoundExpression::Name(receiver) = request.view().expression(member.receiver())? else {
        return None;
    };

    if receiver.generic_argument_list().is_some() {
        return None;
    }

    let BoundReferenceTarget::Surface(bray_symbols::AnySymbolId::Union(union)) = receiver.target() else {
        return None;
    };

    Some(union)
}
