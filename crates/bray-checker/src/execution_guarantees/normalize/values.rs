use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundUnit, CheckedExpressionSemantics, ConstructionInputId,
    ConstructionTarget, SelectedOperation, SemanticSelection, StorageProjection,
};
use bray_symbols::{ConstantValueKind, SemanticValueStore};

use crate::ExecutionCondition;

pub(crate) fn construction_condition(
    expression: BoundExpressionId,
    construction: &bray_bound_tree::SelectedConstruction,
    mut input_value: impl FnMut(&bray_bound_tree::SelectedConstructionInput) -> ExecutionCondition,
) -> ExecutionCondition {
    let fields = construction
        .inputs()
        .iter()
        .filter_map(|input| {
            let (bray_bound_tree::SelectedConstructionInput::Explicit {
                input: identity, ..
            }
            | bray_bound_tree::SelectedConstructionInput::Default {
                input: identity, ..
            }) = input;

            let field = match (construction.target(), identity) {
                (_, ConstructionInputId::StructField(field)) => StorageProjection::ProductField(*field),
                (ConstructionTarget::UnionVariant(variant), ConstructionInputId::UnionPayloadField(field)) => {
                    StorageProjection::ActiveUnionPayloadField { variant, field: *field }
                }
                _ => return None,
            };

            Some((field, input_value(input)))
        })
        .collect::<Vec<_>>();

    let base = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression));

    let base = match construction.target() {
        bray_bound_tree::ConstructionTarget::UnionVariant(variant) => {
            ExecutionCondition::new(crate::ExecutionConditionKind::Tagged(variant, std::sync::Arc::new(base)))
        }
        _ => base,
    };

    ExecutionCondition::constructed(base, fields.into())
}

pub(super) fn constructed_condition(
    expression: BoundExpressionId,
    bound: &BoundExpression,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    value: &mut impl FnMut(BoundExpressionId) -> ExecutionCondition,
) -> Option<ExecutionCondition> {
    if let Some(SemanticSelection::Propagation(selection)) =
        semantics.selections().expression(expression)
        && let BoundExpression::Structured(operation) = bound
    {
        let operand = operation
            .operands()
            .first()
            .expect("checked propagation retains its operand");

        return Some(value(*operand).project(selection.success_projection()));
    }

    if let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) =
        semantics.selections().expression(expression)
        && matches!(
            construction.target(),
            bray_bound_tree::ConstructionTarget::Struct(_)
                | bray_bound_tree::ConstructionTarget::UnionVariant(_)
        )
    {
        return Some(construction_condition(
            expression,
            construction,
            |input| match input {
                bray_bound_tree::SelectedConstructionInput::Explicit {
                    expression,
                    conversion,
                    ..
                } => value(*expression).coerce(
                    values,
                    conversion.source_type(),
                    conversion.target_type(),
                ),
                bray_bound_tree::SelectedConstructionInput::Default { .. } => {
                    ExecutionCondition::unknown()
                }
            },
        ));
    }

    match bound {
        BoundExpression::Structured(operation)
            if matches!(
                operation.kind(),
                bray_bound_tree::BoundStructuredExpressionKind::Tuple
                    | bray_bound_tree::BoundStructuredExpressionKind::Array
            ) =>
        {
            let fields = operation
                .operands()
                .iter()
                .enumerate()
                .map(|(index, operand)| {
                    let index = bray_symbols::SymbolOrdinal::new(
                        u32::try_from(index)
                            .expect("checked aggregate index must fit its bound unit"),
                    );

                    let projection = if operation.kind()
                        == bray_bound_tree::BoundStructuredExpressionKind::Tuple
                    {
                        bray_bound_tree::StorageProjection::TupleElement(index)
                    } else {
                        bray_bound_tree::StorageProjection::ElementFromStart(index)
                    };

                    let ty = semantics.types().expression(*operand)
                        .expect("checked aggregate element retains its value type").ty();

                    (projection, value(*operand).coerce(values, ty, ty))
                })
                .collect::<Vec<_>>();

            Some(ExecutionCondition::constructed(ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)),
                fields.into(),
            ))
        }
        BoundExpression::Structured(operation)
            if operation.kind()
                == bray_bound_tree::BoundStructuredExpressionKind::RepeatedArray =>
        {
            let [operand] = operation.runtime_operands() else {
                return None;
            };

            let ty = semantics.types().expression(expression)?.ty();

            let count = crate::constant::known_array_length(values, ty)?
                .min(ExecutionCondition::WORK_LIMIT);

            let element = semantics.types().expression(*operand)
                .expect("checked repeated element retains its value type").ty();

            let value = value(*operand).coerce(values, element, element);

            let fields = (0..count)
                .map(|index| {
                    (
                        bray_bound_tree::StorageProjection::ElementFromStart(
                            bray_symbols::SymbolOrdinal::new(
                                u32::try_from(index).expect("bounded repeat index must fit"),
                            ),
                        ),
                        value.clone(),
                    )
                })
                .collect::<Vec<_>>();

            Some(ExecutionCondition::constructed(ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)),
                fields.into(),
            ))
        }
        _ => None,
    }
}

pub(crate) fn condition_literals(
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
) -> BTreeMap<BoundExpressionId, ExecutionCondition> {
    semantics
        .literals()
        .entries()
        .iter()
        .map(|literal| {
            let value = values.shared_constant_value_data(literal.value());

            let condition = match value.kind() {
                ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
                _ => ExecutionCondition::new(crate::ExecutionConditionKind::Literal(value)),
            };

            (literal.expression(), condition)
        })
        .collect()
}

pub(super) fn pattern_condition(
    patterns: &BTreeMap<
        bray_bound_tree::BoundPatternId,
        crate::execution_guarantees::PatternMeaning,
    >,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    expression: BoundExpressionId,
    bound: &BoundExpression,
    value: &mut impl FnMut(BoundExpressionId) -> ExecutionCondition,
) -> Option<ExecutionCondition> {
    use bray_bound_tree::BoundStructuredExpressionKind;

    let BoundExpression::Structured(operation) = bound else {
        return None;
    };

    match operation.kind() {
        BoundStructuredExpressionKind::Absence => {
            let ty = semantics.types().expression(expression)?.ty();

            pattern_value(
                values,
                ty,
                bray_bound_tree::PatternPredicate::NullableAbsent,
            )
            .map(|(_, value)| value)
        }
        BoundStructuredExpressionKind::PatternTest => {
            let ([subject], [pattern]) = (operation.operands(), operation.patterns()) else {
                return None;
            };

            Some(patterns.get(pattern)?.condition(&value(*subject)))
        }
        _ => None,
    }
}

pub(crate) fn pattern_value(
    values: &SemanticValueStore,
    ty: bray_symbols::TypeId,
    predicate: bray_bound_tree::PatternPredicate,
) -> Option<(bray_bound_tree::BoundOperator, ExecutionCondition)> {
    use bray_bound_tree::{BoundOperator, PatternPredicate};

    if let PatternPredicate::ActiveUnionVariant(variant) = predicate {
        return Some((BoundOperator::Equal, ExecutionCondition::new(crate::ExecutionConditionKind::Variant(variant))));
    }

    let expected = match predicate {
        PatternPredicate::NullablePresent | PatternPredicate::NullableAbsent => {
            std::sync::Arc::new(bray_symbols::ConstantValueData::new(
                values.unborrowed_type(ty),
                ConstantValueKind::NullableAbsent,
            ))
        }
        PatternPredicate::Literal(literal) => values.shared_constant_value_data(literal.value()),
        PatternPredicate::Constant(term) => {
            let term = values.constant_term_data(term);

            let bray_symbols::ConstantTermData::Value(constant) = term else {
                return None;
            };

            values.shared_constant_value_data(*constant)
        }
        _ => return None,
    };

    let expected = match expected.kind() {
        ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
        _ => ExecutionCondition::new(crate::ExecutionConditionKind::Literal(expected)),
    };

    let operator = if predicate == PatternPredicate::NullablePresent {
        BoundOperator::NotEqual
    } else {
        BoundOperator::Equal
    };

    Some((operator, expected))
}

/// What a pattern states about the parts of its subject.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum PatternMeaning {
    /// The part reached through these projections compares to a value or has a variant.
    Test(
        std::sync::Arc<[bray_bound_tree::StorageProjection]>,
        bray_bound_tree::BoundOperator,
        ExecutionCondition,
    ),
    /// Every meaning holds. Without meanings, the pattern states nothing.
    All(std::sync::Arc<[PatternMeaning]>),
    /// One of the alternatives holds.
    Any(std::sync::Arc<[PatternMeaning]>),
}

impl PatternMeaning {
    /// The condition that this meaning states about one subject.
    pub(crate) fn condition(&self, subject: &ExecutionCondition) -> ExecutionCondition {
        let combine = |operator, parts: &[Self], empty| {
            parts
                .iter()
                .map(|part| part.condition(subject))
                .reduce(|left, right| ExecutionCondition::operation(operator, vec![left, right]))
                .unwrap_or_else(|| ExecutionCondition::boolean(empty))
        };

        match self {
            Self::Test(path, operator, expected) => ExecutionCondition::pattern(
                path.iter().fold(subject.clone(), |part, projection| part.project(*projection)),
                *operator,
                expected.clone(),
            ),
            Self::All(parts) => combine(bray_bound_tree::BoundOperator::LogicalAnd, parts, true),
            Self::Any(parts) => combine(bray_bound_tree::BoundOperator::LogicalOr, parts, false),
        }
    }
}

/// Returns the meaning of every pattern whose tests all have a known condition.
pub(crate) fn pattern_conditions(
    unit: &BoundUnit,
    patterns: &bray_bound_tree::CheckedPatterns,
    values: &SemanticValueStore,
) -> BTreeMap<bray_bound_tree::BoundPatternId, PatternMeaning> {
    patterns
        .patterns()
        .iter()
        .filter_map(|entry| {
            Some((entry.pattern(), pattern_meaning(unit, patterns, values, entry.pattern(), &[])?))
        })
        .collect()
}

/// Returns what a pattern states about the part of the subject at `path`.
fn pattern_meaning(
    unit: &BoundUnit,
    patterns: &bray_bound_tree::CheckedPatterns,
    values: &SemanticValueStore,
    pattern: bray_bound_tree::BoundPatternId,
    path: &[bray_bound_tree::StorageProjection],
) -> Option<PatternMeaning> {
    use bray_bound_tree::{BoundPatternKind, PatternPredicate, PatternRefutability};

    let entry = patterns.pattern(pattern)?;

    if entry.refutability() == PatternRefutability::Irrefutable {
        return Some(PatternMeaning::All([].into()));
    }

    let bound = unit.view().pattern(pattern).expect("checked pattern is bound");

    let children = bound.children().iter().map(|child| {
        let projection = patterns.pattern(*child).expect("checked child pattern exists").projection();
        let path = path.iter().copied().chain(projection.map(Into::into)).collect::<Vec<_>>();

        pattern_meaning(unit, patterns, values, *child, &path)
    });

    if bound.kind() == BoundPatternKind::Alternative {
        return Some(PatternMeaning::Any(children.collect::<Option<_>>()?));
    }

    // A shape test holds for every value of the input type.
    let own = match entry.test() {
        Some(
            PatternPredicate::ProductShape(_)
            | PatternPredicate::TupleShape(_)
            | PatternPredicate::ArrayShape(_)
            | PatternPredicate::OwnedTarget,
        ) => None,
        Some(test) => {
            let (operator, expected) = pattern_value(values, entry.input_type(), test)?;

            Some(PatternMeaning::Test(path.into(), operator, expected))
        }
        None if bound.kind() == BoundPatternKind::Grouped => None,
        None => return None,
    };

    let mut parts = own.into_iter().map(Some).chain(children).collect::<Option<Vec<_>>>()?;

    parts.retain(|part| !matches!(part, PatternMeaning::All(parts) if parts.is_empty()));

    Some(if parts.len() == 1 { parts.remove(0) } else { PatternMeaning::All(parts.into()) })
}

pub(super) fn conversion_condition(
    expression: BoundExpressionId,
    bound: &BoundExpression,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    resolve: &mut impl FnMut(BoundExpressionId) -> ExecutionCondition,
) -> Option<ExecutionCondition> {
    use bray_bound_tree::{
        BoundExpression, ConversionTarget, SelectedOperation, SemanticSelection,
    };

    let BoundExpression::Conversion(conversion) = bound else {
        return None;
    };

    let Some(SemanticSelection::Operation(SelectedOperation::Conversion(selected))) =
        semantics.selections().expression(expression)
    else {
        return None;
    };

    match selected.target() {
        ConversionTarget::Identity
        | ConversionTarget::CallableContract
        | ConversionTarget::BuiltInScalar => Some(resolve(conversion.operand())),
        ConversionTarget::NullablePresent => Some(resolve(conversion.operand()).coerce(
            values,
            selected.source_type(),
            selected.target_type(),
        )),
        _ => None,
    }
}

/// Resolve a loan's current slot identity from the checked access path.
pub(crate) fn storage_borrow_identity(
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    storage: &bray_bound_tree::StoragePlan,
    current: &(impl crate::execution_guarantees::ExecutionValues + ?Sized),
    path: &bray_bound_tree::StoragePath,
) -> Option<ExecutionCondition> {
    let root = crate::ExecutionPlace::storage_identity(storage, path.root)?;

    let mut identity = if matches!(storage.identity(path.root), Some(bray_bound_tree::StorageIdentity::PostconditionResult(_))) {
        ExecutionCondition::result()
    } else {
        let aggregate = !path.projections.is_empty() && storage.storage_type(path.root)
            .is_some_and(|ty| !known.type_representation(values, ty)
                .is_some_and(crate::representation::is_scalar_value));

        if aggregate && let Some(value) = root.value_in(current)
            .filter(|value| value.ownership_identity().is_some() || value.is_reference()) {
            value.referent_owner_identity()
        } else {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&root)))
        }
    };

    // Follow the checked reference boundaries in this existing access path.
    // A stored view observes its referent, not the slot storing the view.
    for index in 0..path.projections.len() {
        let ty = if index == 0 {
            storage.storage_type(path.root)
        } else {
            storage.access_at(path.root, &path.projections[..index])
                .and_then(|access| storage.access(access)).map(|access| access.reached_type())
        };

        if ty.is_some_and(|ty| matches!(values.type_data(ty), bray_symbols::TypeData::Borrow { .. })) {
            let prefix = root.clone().project(&path.projections[..index])?;

            if let Some(value) = prefix.value_in(current) {
                identity = value.referent_owner_identity();
            }
        }

        identity = identity.project(path.projections[index]);
    }

    Some(identity)
}

pub(super) fn borrowed_condition(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    storage: Option<&bray_bound_tree::StoragePlan>,
    current: &(impl crate::execution_guarantees::ExecutionValues + ?Sized),
    expression: BoundExpressionId,
    operand: BoundExpressionId,
    value: ExecutionCondition,
) -> ExecutionCondition {
    let scalar = semantics.types().expression(operand)
        .and_then(|entry| known.type_representation(values, entry.ty()))
        .is_some_and(crate::representation::is_scalar_value);

    if !scalar && (value.ownership_identity().is_some() || value.is_reference()) {
        return value.borrowed();
    }

    // Equal scalar contents can prove ordinary tests without equating storage authority.
    let identity = storage.and_then(|storage| {
        let plan = storage.occurrence_plans(expression.into())
            .find(|plan| matches!(plan.purpose(), bray_bound_tree::StorageAccessPurpose::Borrow(_)))?;

        storage_borrow_identity(values, known, storage, current, storage.logical_path(plan.access())?)
    }).or_else(|| super::expression::expression_place(unit, semantics, values, operand).map(|place| {
        let result = matches!(place.reference(), Some(bray_bound_tree::BoundReferenceTarget::Local(
            bray_symbols::AnyLocalSymbolId::PostconditionResult(_))));

        if result {
            place.projections.iter().fold(ExecutionCondition::result(), |value, projection| value.project(*projection))
        } else {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::initial(&place)))
        }
    })).unwrap_or_else(|| ExecutionCondition::new(crate::ExecutionConditionKind::Expression(operand)));

    if !scalar {
        return ExecutionCondition::reference_value(identity.borrowed(), value);
    }

    let value = if identity == value || value == ExecutionCondition::unknown() {
        identity
    } else {
        ExecutionCondition::scalar_observation(identity, value)
    };

    value.borrowed()
}

pub(super) fn structured_condition(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    storage: Option<&bray_bound_tree::StoragePlan>,
    current: &(impl crate::execution_guarantees::ExecutionValues + ?Sized),
    expression: BoundExpressionId,
    operation: &bray_bound_tree::BoundStructuredExpression,
    evaluate: &mut impl FnMut(BoundExpressionId) -> ExecutionCondition,
) -> ExecutionCondition {
    match operation {
        operation
            if operation.kind() == bray_bound_tree::BoundStructuredExpressionKind::Absence =>
        {
            let ty = semantics
                .types()
                .expression(expression)
                .expect("checked absence retains its nullable type")
                .ty();

            pattern_value(
                values,
                ty,
                bray_bound_tree::PatternPredicate::NullableAbsent,
            )
            .expect("nullable absence has an established value")
            .1
        }
        operation
            if operation.kind() == bray_bound_tree::BoundStructuredExpressionKind::SliceIndex
                && matches!(
                    semantics.selections().expression(expression),
                    Some(SemanticSelection::Operation(SelectedOperation::Index {
                        target: bray_bound_tree::IndexTarget::ArraySlice | bray_bound_tree::IndexTarget::Slice,
                        ..
                    }))
                ) =>
        {
            // Name the evaluated range without inventing element contents.
            // The enclosing borrow supplies access to the projected storage.
            ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression))
        }
        operation
            if operation.kind() == bray_bound_tree::BoundStructuredExpressionKind::ElementIndex
                && matches!(
                    semantics.selections().expression(expression),
                    Some(SemanticSelection::Operation(SelectedOperation::Index {
                        target: bray_bound_tree::IndexTarget::ArrayElement,
                        ..
                    }))
                ) =>
        {
            let [receiver, index] = operation.operands() else {
                return ExecutionCondition::unknown();
            };

            let index = evaluate(*index);

            let crate::ExecutionConditionKind::Literal(index) = index.kind() else {
                return ExecutionCondition::unknown();
            };

            let ConstantValueKind::Integer(index) = index.kind() else {
                return ExecutionCondition::unknown();
            };

            let Some(index) = index.to_u64().and_then(|index| u32::try_from(index).ok()) else {
                return ExecutionCondition::unknown();
            };

            evaluate(*receiver).project(bray_bound_tree::StorageProjection::ElementFromStart(
                bray_symbols::SymbolOrdinal::new(index),
            ))
        }
        operation
            if operation.kind() == bray_bound_tree::BoundStructuredExpressionKind::Conditional =>
        {
            if operation.blocks().len() != operation.operands().len() + 1 {
                return ExecutionCondition::unknown();
            }

            let mut branches = Vec::new();

            for block in operation.blocks() {
                let block = unit
                    .view()
                    .block(*block)
                    .expect("conditional retains its branch block");

                let [bray_bound_tree::BoundBlockItem::Expression(yielded)] = block.items() else {
                    return ExecutionCondition::unknown();
                };

                let Some(BoundExpression::ControlTransfer(transfer)) =
                    unit.view().expression(*yielded)
                else {
                    return ExecutionCondition::unknown();
                };

                if transfer.kind() != bray_bound_tree::BoundControlTransferKind::Yield {
                    return ExecutionCondition::unknown();
                }

                let Some(operand) = transfer.operand() else {
                    return ExecutionCondition::unknown();
                };

                branches.push(evaluate(operand));
            }

            let mut value = branches
                .pop()
                .expect("Boolean conditional retains its else branch");

            for (guard, branch) in operation.operands().iter().zip(branches).rev() {
                let guard = evaluate(*guard);

                value = ExecutionCondition::operation(
                    bray_bound_tree::BoundOperator::LogicalOr,
                    vec![
                        ExecutionCondition::operation(
                            bray_bound_tree::BoundOperator::LogicalAnd,
                            vec![guard.clone(), branch],
                        ),
                        ExecutionCondition::operation(
                            bray_bound_tree::BoundOperator::LogicalAnd,
                            vec![
                                ExecutionCondition::operation(
                                    bray_bound_tree::BoundOperator::LogicalNot,
                                    vec![guard],
                                ),
                                value,
                            ],
                        ),
                    ],
                );
            }

            value
        }
        operation
            if matches!(
                operation.kind(),
                bray_bound_tree::BoundStructuredExpressionKind::Condition
                    | bray_bound_tree::BoundStructuredExpressionKind::Borrow
                    | bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary
            ) =>
        {
            let Some(operand) = operation.operands().first() else {
                return ExecutionCondition::unknown();
            };

            let value = evaluate(*operand);

            match operation.kind() {
                bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary => {
                    value.requiring_trusted_predicates()
                }
                bray_bound_tree::BoundStructuredExpressionKind::Borrow => {
                    borrowed_condition(unit, semantics, values, known, storage, current, expression, *operand, value)
                }
                _ => value,
            }
        }
        _ => ExecutionCondition::unknown(),
    }
}
